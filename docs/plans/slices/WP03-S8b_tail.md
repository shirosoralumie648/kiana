## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-interactive` 已含
  `kiana-core`、`kiana-config`、`kiana-json`、`serde_json`、`kiana-tui`、`kiana-ui-kit`、
  `tempfile`；`kiana-core` 已含 `serde_json`。任何一处出现 `Cargo.lock` 变化即为失败。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要重排无关代码。
  fmt 基线：`kiana-core` 有 3 处 `Diff in`（`src/file_lock.rs:52`、`src/file_lock.rs:108`、
  `src/lib.rs:122`），本切片**不得新增**；`kiana-interactive` 与 `kiana-coding-agent`
  必须保持零输出。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`crates/kiana-core/tests/slash_commands.rs`
  的 fixture 文件一个字节都不改；两个整表用例按 D2 改为“fixture + 原生扩展”对齐。
- 写入磁盘的 JSON 必须走 `kiana-json`：单测里写设置文件用 `kiana_json::stringify`。
  渲染报告是纯文本 `String`，允许 `format!`/`push_str`，不要序列化成 JSON。
- 单线程事件循环：`commands/doctor.rs` 只用同步代码 + `Rc`/`RefCell`，不要引入线程或 `Send` 改造；
  不新增 `spawn_local`。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**；新增测试不要调用 `std::env::set_var`。
- `/doctor` 必须保持只读：不得写、锁、创建任何配置文件或目录；配置层级只读 `ConfigLayerView::collect`。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-core/src/slash_commands.rs`
  - `crates/kiana-core/tests/slash_commands.rs`
  - `crates/kiana-interactive/src/interactive_mode.rs`
  - `crates/kiana-interactive/src/interactive_mode/commands/mod.rs`
  - `crates/kiana-interactive/src/interactive_mode/commands/doctor.rs`（新建）
  - `crates/kiana-interactive/tests/interactive_mode_config_reload.rs`
  - `crates/kiana-coding-agent/src/app.rs`
  - `docs/plans/slices/WP03-S8b_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-core -p kiana-interactive -p kiana-coding-agent
cargo nextest run -p kiana-core --lib slash_commands
cargo nextest run -p kiana-core --test slash_commands
cargo nextest run -p kiana-interactive --lib doctor
cargo nextest run -p kiana-interactive --test interactive_mode_config_reload
cargo nextest run -p kiana-interactive --test interactive_mode_commands
cargo nextest run -p kiana-session --test panel_commands
cargo nextest run -p kiana-coding-agent --lib doctor
cargo fmt --check -p kiana-core
cargo fmt --check -p kiana-interactive
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-core
cargo clippy -p kiana-interactive
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- `cargo fmt --check -p kiana-core` 的 `Diff in` 必须仍为 3 处且文件集合不变；
  `-p kiana-interactive`、`-p kiana-coding-agent` 必须零输出。
- `cargo check`/`clippy` 不得出现 error；既有 warning 可以保留，但不得新增本切片引入的 warning。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（不在本切片
  运行的测试二进制里）。如遇其他时序失败，先重试两次并如实记录；不要改测试或放宽断言。
- 新增的 `/doctor` 派发用例会读默认配置路径（进程环境 + 临时 cwd）；只断言 D7 列出的稳定子串，
  若因环境差异失败，先重试两次，仍失败则在报告第 5 节写明实际输出，**不得删断言**。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。

## 完成定义

- `BUILTIN_SLASH_COMMANDS` 为 27 项：`settings` 之后是 `config`、`doctor`，其余 25 项
  名称/描述/hint/顺序不变；模块文档与 vec 注释不再出现“25 项/24 项”的过时表述
  （`table_has_the_27_builtin_entries_in_order` 通过）。
- `crates/kiana-core/tests/slash_commands.rs` 两个整表用例通过，fixture 文件未改动
  （`git status --short` 不出现该 fixture）。
- `InteractiveModeOptions` 新增 `doctor_checks: Option<Vec<kiana_core::doctor::Check>>`；
  `app.rs` 的 Interactive 构造点注入 `collect_checks(agent_dir, session_cwd).await`；
  其余 22 个构造点不需要改动（`..Default::default()`）。
- `commands/doctor.rs` 提供 `handle_doctor_command`、`render_doctor_report`、
  `doctor_status_line`，渲染格式逐字符合 D5；两个单测通过；`/doctor` 报告进聊天区、
  `doctor：N 项检查，M 项失败` 进状态行（`show_status`，不是 `show_warning`）。
- `/config` 分派复用 `show_settings_selector()`；`config_slash_opens_same_settings_panel`
  通过，两次渲染逐行相等且含 `Type to search`。
- `doctor_slash_renders_report_and_fail_count` 通过（状态行精确等于
  `doctor：11 项检查，1 项失败`，聊天区含报告标题、FAIL 行、层级标题与汇总行）。
- `cargo nextest run -p kiana-interactive --test interactive_mode_commands` 全绿（既有 `/settings`
  用例不受影响）；`cargo nextest run -p kiana-session --test panel_commands` 全绿
  （面板命令与内置表无重名）。
- 三个 crate 的 `cargo check`/`cargo clippy` 通过；fmt 基线不退化；`Cargo.lock` 无变化。
- 报告六节齐全，第 4 节写明 D8 要求的四处取舍，第 5 节写明 13 项漂移与快照时效性。
