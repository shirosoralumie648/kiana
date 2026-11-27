## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-config` 已含 `sha2`、
  `serde_json`、`tempfile`；`kiana-core` 已含 `serde_json`、`kiana-json`；`kiana-coding-agent` 的
  dev-deps 已含 `insta`/`tempfile`。任何一处出现 `Cargo.lock` 变化即为失败。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要重排无关代码。
  fmt 基线：`kiana-core` 有 3 处 `Diff in`（`src/file_lock.rs:52`、`src/file_lock.rs:108`、
  `src/lib.rs:122`），本切片**不得新增**（新模块声明必须按字母序放在 `diagnostics` 与 `event_bus`
  之间）；`kiana-config` 与 `kiana-coding-agent` 必须保持零输出。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、
  `docs/plans/`（本切片任务书/报告除外）、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`crates/kiana-coding-agent/tests/doctor.rs`
  的原有 7 个用例必须保持通过；唯一允许的改动是给两处 `render_json_report` 调用补
  `&ConfigLayerView::empty()` 参数。
- 写入磁盘/进协议的 JSON 必须走 `kiana-json`：测试里写设置文件用 `kiana_json::stringify`，
  渲染报告用 `kiana_json::stringify` / `stringify_pretty`；`serde_json::json!` 只用于构造 `Value`。
- 单线程事件循环：不要引入线程或 `Send` 改造；测试用 `#[cfg(test)]` 单测或既有同步 `#[test]`。
- **测试不得在 `ENV_LOCK` 之外改进程环境变量**；新增测试不要调用 `std::env::set_var`。
- doctor 必须保持只读：不得写、锁、创建任何配置文件或目录。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-core/src/doctor.rs`（新建）
  - `crates/kiana-core/src/lib.rs`
  - `crates/kiana-config/src/settings/layer_view.rs`（新建）
  - `crates/kiana-config/src/settings/mod.rs`
  - `crates/kiana-config/src/settings/strict.rs`
  - `crates/kiana-coding-agent/src/doctor.rs`
  - `crates/kiana-coding-agent/tests/doctor.rs`
  - `crates/kiana-coding-agent/tests/snapshots/doctor__json_layers.snap`（新建）
  - `crates/kiana-coding-agent/tests/snapshots/doctor__layers_human.snap`（新建）
  - `docs/plans/slices/WP03-S8a_result.md`（报告本身）
- 修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-core -p kiana-config -p kiana-coding-agent
cargo nextest run -p kiana-core --lib doctor
cargo nextest run -p kiana-config layer_view
cargo nextest run -p kiana-coding-agent --lib doctor
INSTA_UPDATE=always cargo nextest run -p kiana-coding-agent --test doctor doctor_json_includes_config_layer_view
cargo nextest run -p kiana-coding-agent --test doctor
cargo test --doc -p kiana-config
cargo fmt --check -p kiana-core
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-core
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- 快照必须先用 `INSTA_UPDATE=always` 生成 `.snap`，再不带该变量重跑确认通过；
  `git status --short` 中不得出现 `*.snap.new`，`*.snap` 必须入库。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（不在本切片
  运行的测试二进制里）；如遇其他时序失败，先重试两次并如实记录。
- 若沙箱内测试失败且原因明显是环境限制（例如端口绑定），记录命令与错误并继续；
  不要因此改测试或放宽断言。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `cargo fmt --check -p kiana-core` 的 `Diff in` 数量必须仍为 3 且文件集合不变；
  `-p kiana-config`、`-p kiana-coding-agent` 必须零输出。
- `cargo check`/`clippy` 不得出现 error；既有 warning 可以保留，但不得新增本切片引入的 warning。

## 完成定义

- `crates/kiana-core/src/doctor.rs` 存在于 `lib.rs` 的 `diagnostics` 与 `event_bus` 之间，
  导出 `CheckStatus`/`Check`/`Summary`/`summarize`/`exit_code`/`summary_has_failure`（后者由私有改 `pub`），
  含单测 `summary_and_exit_code_follow_statuses`；coding-agent 通过 `pub use` 复用并删除本地定义。
- `crates/kiana-config/src/settings/layer_view.rs` 提供 `ConfigLayerView`/`ConfigLayerViewEntry`、
  `collect`/`collect_with_paths`/`empty`/`fingerprint`/`layers`/`to_json_value`，字段口径与 D2 完全一致
  （11 层、`path` 仅在文件存在时非空、`applied=false` 仅用于存在但未进入 `resolve()` 的层、
  聚合指纹来自 `load_for_validation`）；含单测 `empty_view_has_no_layers_and_empty_fingerprint`。
- `Severity::as_str` 返回 `"warning"`/`"error"`。
- coding-agent 的 `render_report`/`render_json_report` 接受 `&ConfigLayerView`；JSON 的 `config`
  键序为 `{fingerprint, layers, watch, audit}`，层条目键序与诊断投影键序逐字符合 D2/D4；
  人读块格式逐字符合 D4，且空视图时输出与旧版逐字一致。
- 新集成用例 `doctor_json_includes_config_layer_view` 通过，覆盖 D5 的全部断言，并生成两个快照；
  原始 7 个 doctor 用例全部通过（包括 `doctor_never_prints_credential_values` 与
  `doctor_never_echoes_file_content_from_parse_errors`）。
- `cargo nextest run -p kiana-coding-agent --test doctor` 全绿；`cargo test --doc -p kiana-config` 通过；
  三个 crate 的 `cargo check`/`cargo clippy` 通过；fmt 基线不退化。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、`git status --short`），
  第 4、5 节写出 D6 要求的三处偏差；第 5 节明确写出“`/config`、`/doctor` 与命令表 25 → 27 属 S8b”。
