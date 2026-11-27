## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-json`、
  `kiana-theme`、`kiana-config`、`tempfile`、`tokio` 都是 `kiana-interactive` 的现有依赖；
  `kiana-json` 也是 `kiana-rpc-print` 的现有依赖。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查
  重排无关代码。fmt 基线：`cargo fmt --check -p kiana-interactive` 当前零输出（必须保持）；
  `cargo fmt --check -p kiana-rpc-print` 当前有 3 处 `Diff in`
  （`src/daemon.rs`、`src/json_event.rs`、`src/rpc_mode.rs`），本切片**不得新增差异**。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。
- 写入磁盘的 JSON 必须走 `kiana-json`：测试里写设置文件用 `kiana_json::stringify`。
- 单线程事件循环：测试用 `#[tokio::test(flavor = "current_thread")]` +
  `common::run_local`；不要引入线程或 `Send` 改造。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**：新测试文件不要调用
  `std::env::set_var`（包括 `KIANA_OFFLINE`）。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-interactive/src/interactive_mode/events.rs`
  - `crates/kiana-interactive/tests/interactive_mode_config_reload.rs`（新建）
  - `crates/kiana-rpc-print/tests/json_event_parity.rs`
  - `docs/plans/slices/WP03-S7c_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-interactive
cargo check -p kiana-rpc-print
cargo nextest run -p kiana-interactive --test interactive_mode_config_reload --test interactive_mode_events
cargo nextest run -p kiana-rpc-print --test json_event_parity
cargo fmt --check -p kiana-interactive
cargo fmt --check -p kiana-rpc-print
cargo clippy -p kiana-interactive
cargo clippy -p kiana-rpc-print
git diff --stat
git status --short
```

说明：

- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`
  （不在本切片运行的测试二进制里）；如遇其他时序失败，先重试两次并如实记录。
- 若沙箱内测试失败且原因明显是环境限制（例如端口绑定），记录命令与错误并继续；
  不要因此改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。
- `cargo fmt --check -p kiana-interactive` 必须零输出；`-p kiana-rpc-print` 的
  `Diff in` 数量必须仍为 3，且不得出现在 `tests/json_event_parity.rs`。

## 完成定义

- `events.rs` 新增 `ConfigChanged` 分支，位置在 `Condensation` 之后、`_ => {}` 之前；
  `applied=true` 时依次调用 `apply_runtime_settings()`、`apply_theme_from_settings()`，
  再 `show_status("配置已热加载（{source}）：{file}{keys}")`；`applied=false` 时
  `show_warning("配置变更未生效（{source}）：{reason}")`，`reason` 缺省「已阻止」；
  分支末尾 `request_render()`。
- 新测试文件包含 `external_settings_edit_applies_theme_within_one_second`（逐字）与
  一个 blocked 用例，二者全部通过；前者在 1 秒预算内核验主题、`get_theme()` 与中文
  状态行，且夹具预建 `<cwd>/.kiana/settings.json`。
- `json_event_parity.rs` 的 `config_changed` parity 用例锁定 applied 与 blocked 两种
  wire 形状（含 `blockReason`、`keys: []`、结尾 `\n`、与 `kiana-json` 逐字节一致）。
- `cargo nextest run -p kiana-interactive --test interactive_mode_config_reload
  --test interactive_mode_events` 与
  `cargo nextest run -p kiana-rpc-print --test json_event_parity` 全部通过；
  两个 crate 的 `cargo check`、`cargo clippy` 通过；fmt 基线不退化。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、
  `git status --short`），第 5 节明确写出「设置面板打开时是一次性快照，外部变更需
  重开面板才刷新；`/config` 与 `/doctor` 属 S8」。
