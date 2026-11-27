## 硬性约束

1. 不得执行 `git commit`、`git push`、`git stash`、`git reset`、`git checkout` 等任何改写仓库状态或历史的操作；改动留在工作区。
2. 不升级、不新增任何依赖；`Cargo.lock` 必须零变化（不出现 `Cargo.lock` diff）。本切片只写测试与文档，预期零生产代码改动。
3. 禁止用 `cargo fmt` 修改文件，只能 `cargo fmt --check`。改动前基线（本机实测）：
   - `kiana-session` 共 54 处差异、18 个文件（`src/agent_session/core_init.rs` 的 2 处属基线；其余文件不在本切片触点内）；
   - `kiana-tools` 0 处（`cargo fmt --check -p kiana-tools` 退出 0）；
   - `kiana-config` 0 处（退出 0）；
   - `kiana-core` 3 处、2 个文件（`src/file_lock.rs` 2 处、`src/lib.rs` 1 处，属基线）；
   - 本切片新增的 3 个 Rust 测试文件必须 rustfmt-clean，不得增加上述任何计数。统计命令：`grep -c '^Diff in '`，按文件聚合用 `grep '^Diff in ' <log> | sed -E 's/:[0-9]+:?$//' | sort | uniq -c`。
4. 不得删除既有用例、不得新增 `#[ignore]`、不得放宽既有断言；**不得修改任何既有测试文件**（`shell_settings.rs`、`settings_migrations.rs`、`config_schemas.rs`、`shell_timeout.rs`、`shell_login.rs`、`background_retention.rs`、`sdk_session_manager.rs`、`telemetry_wiring.rs` 等只回归），也不得修改 `tests/common/mod.rs`、`tests/session_support/mod.rs`。
5. 测试不得在 `ENV_LOCK` 之外修改进程环境变量。**本切片所有用例不得调用 `std::env::set_var` / `remove_var`**：兼容性场景全部由显式文件内容与显式参数驱动。
6. 落盘 JSON 走 `kiana-json`：旧会话文件首行用 `kiana_json::stringify` 生成；AC17 golden 用 `kiana_json::stringify(&serde_json::to_value(&message)?)` 断言；新增 fixture 必须无尾随换行。不得使用 `sort_js_keys`（会破坏键序 golden），不得直接 `serde_json::to_string` 写盘。
7. 保持单线程 `LocalSet` 语义：需要引擎/会话的用例一律用 `session_support::run` 包裹；不引入新线程或周期任务；取消仍用 `CancellationToken`（本切片无新增异步取消逻辑）。
8. 只改「触点表」列出的文件。`ARCHITECTURE.md` 白名单**仅** §4 新增 `### 4.11 Shell cwd 状态` 与附录 A 加一行，其他章节一律不动；发现必须触及其它文件时，先在报告里说明理由，不要静默扩大范围。
9. 不修改 `reference_project/`、`CLAUDE.md`、`docs/implementation/`、`schemas/`；`docs/plans/` 只写 `WP05-S8_result.md`（不要碰 `docs/plans/README.md`、`ROADMAP.md`、`slices/` 下的既有文件）。
10. 新增注释/文档全部中文；测试名、断言消息、错误文案保持原有英文风格。
11. **`cargo test` 不得作为验收门禁**；门禁一律用 `cargo nextest run`（每个测试独立进程）。新增测试二进制内的全部测试都必须能在 nextest 下独立通过。
12. `cargo check` 的 `--tests` 只出现一次；clippy/fmt 的退出码要重定向到文件后单独 `echo $?`。

## 构建与自检

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target

# 编译
cargo build -p kiana-env
cargo check -p kiana-session --tests
cargo check -p kiana-tools --tests

# 选择器自检（匹配数必须 > 0，否则说明测试名写错）
cargo nextest list -p kiana-session --test shell_compat
cargo nextest list -p kiana-session --test shell_headless -E 'test(headless_shell_smoke)'
cargo nextest list -p kiana-tools --test shell_diagnostics -E 'test(shell_diagnostics_byte_golden)'

# 新增验收（必须用 nextest）
cargo nextest run -p kiana-session --test shell_compat
cargo nextest run -p kiana-session --test shell_headless
cargo nextest run -p kiana-tools --test shell_diagnostics

# 兼容性既有用例回归（不修改，只跑）
cargo nextest run -p kiana-config --test shell_settings
cargo nextest run -p kiana-config --test settings_migrations
cargo nextest run -p kiana-config --test config_schemas
cargo nextest run -p kiana-tools --test shell_timeout
cargo nextest run -p kiana-tools --test shell_login
cargo nextest run -p kiana-session --test shell_cwd_state
cargo nextest run -p kiana-session --test sdk_session_manager
cargo nextest run -p kiana-session --test background_retention

# 五个 crate 全量（AC18；已知时序 flake 允许重试两次并注明）
cargo nextest run -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions

# 依赖面
cargo tree -p kiana-session --edges normal | grep -c kiana-interactive || true

# 格式（只校验；基线见硬性约束第 3 条）
cargo fmt --check -p kiana-config -p kiana-tools -p kiana-core -p kiana-session > /tmp/WP05-S8-fmt.txt 2>&1; echo $?
grep -c '^Diff in ' /tmp/WP05-S8-fmt.txt
grep '^Diff in ' /tmp/WP05-S8-fmt.txt | sed -E 's/:[0-9]+:?$//' | sort | uniq -c

# clippy 基线（开工前先跑一次）与收尾对比
cargo clippy -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > target/wp05-s8-clippy-baseline.txt
# ……写测试……
cargo clippy -p kiana-config -p kiana-tools -p kiana-core -p kiana-session -p kiana-permissions --all-targets --message-format=short 2>&1 | grep -E 'warning:|error:' | sort | uniq -c > target/wp05-s8-clippy-after.txt
diff target/wp05-s8-clippy-baseline.txt target/wp05-s8-clippy-after.txt

# 工作区
git diff --stat
git status --short
git diff -- Cargo.lock
find crates -name '*.snap.new'
```

已知环境限制：`continuity_wiring` 在默认 bwrap 沙箱下若出现 `bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted`，用项目支持的 Landlock 后端补充复跑并在报告中注明，不得修改用例绕过：`KIANA_SANDBOX=landlock cargo nextest run -p kiana-session --test continuity_wiring`。`continuity_wiring` 与其他已知时序用例失败时允许重试两次，仍失败则如实报告。

## 完成定义

- [ ] `crates/kiana-session/tests/shell_compat.rs` 存在，且恰有 3 个用例：
      `legacy_settings_load_and_start_session`、`legacy_session_resume_starts_in_the_recorded_cwd`、
      `legacy_background_journal_is_readable_and_pruned_by_retention`；断言逐条覆盖任务书 D1
      （诊断顺序与精确文案、`drain_errors` 为空、`get_shell_path`、会话启动、旧 header 的
      `session_cwd` 与 `cd sub`、resume 后回到项目目录、旧 journal 最小 JSON 默认值、
      `process_lost` 终态化、A 输出删除 / R 输出保留、`prune.removed`/`missing`/`removed_bytes`）。
- [ ] `crates/kiana-session/tests/shell_headless.rs` 存在，恰有 1 个用例 `headless_shell_smoke`，
      内部顺序覆盖主路径（`details.is_none()`、content 含 `ok`、`session_cwd` 等于 tempdir、
      `sweep_background_tasks().is_none()`）与快照失败路径（ENOTDIR，`shellDiagnostics`
      长度 1、`type=="warning"`、消息含既有常量文案、content 不含诊断、`is_error==false`）。
- [ ] `crates/kiana-tools/tests/shell_diagnostics.rs` 存在，恰有 1 个用例
      `shell_diagnostics_byte_golden`，用 `kiana_json::stringify` 对比
      `include_str!("fixtures/shell_diagnostics_golden.json")`。
- [ ] `crates/kiana-tools/tests/fixtures/shell_diagnostics_golden.json` 存在，字节精确等于任务书
      D3 给出的单行 JSON，**无尾随换行**（`tail -c 1 | xxd` 为 `7d`）。
- [ ] `docs/shell-runtime.md` 存在，覆盖任务书 D4 的 10 个章节与全部键、默认值、范围、校验文案、
      Q1/Q2/Q4/Q5/Q8、旧键迁移与回滚步骤、两个诊断通道。
- [ ] `ARCHITECTURE.md` 仅新增 §4.11 与附录 A 一行，内容覆盖 `ShellCwdState` 的所有权、
      传播、优先级、越界重置与不跨 resume；`git diff -- ARCHITECTURE.md` 只含这两处。
- [ ] `schema.rs:242-243` 与 `config_schemas.rs` 的 65/63 计数**未被修改**（只核验，报告写明
      “已核对，无需改动”）；`grep -in shell docs/implementation/kiana-v1/SPEC-V1.1-DELTA.md`
      无相关章节，报告写“无需改”。
- [ ] 新增验收 3 条命令全部通过；回归命令全部通过；五 crate 全量零失败（已知 flake 重试后通过并注明）。
- [ ] `cargo tree -p kiana-session --edges normal | grep -c kiana-interactive || true` 输出 `0`；
      `find crates -name '*.snap.new'` 为空；`Cargo.lock` 零差异。
- [ ] `cargo fmt --check` 与基线一致（session 54 处/18 文件、core 3 处/2 文件、tools 与 config 为 0），
      新增文件零新增；clippy 五个 crate 与开工前基线逐行一致（无新增 warning）。
- [ ] 未删除用例、未新增 `#[ignore]`、未放宽断言；未修改既有测试文件与夹具；未修改进程环境变量；
      新增注释/文档为中文。
- [ ] `docs/plans/slices/WP05-S8_result.md` 报告包含六节：
      1. 改动文件与每个文件的行为变化；
      2. 新增验收的原始命令与结果（逐用例列出关键断言结论，含 golden 字节核对方式）；
      3. 回归与自检的原始命令与结果（含 fmt 计数、clippy 基线对比、依赖面、snap.new）；
      4. 与任务书的偏差（逐条理由；**必须覆盖任务书「与 plan 的已知偏差」第 1–7 条**：65/63 只核验、
         迁移用例 S1 已交付、AC17 fixture 只新增一个、ENOTDIR 注入、ARCHITECTURE 白名单理由、
         SPEC 无需改、旧 transcript 由既有用例覆盖）；若发现并修复了产品缺陷，也在此节单列；
      5. 未做/偏离（如有，逐条理由；并说明 AC18 文档项与 `SPEC-V1.1-DELTA.md` 的结论）；
      6. `git status --short` 与 `git diff --stat` 原始输出。
