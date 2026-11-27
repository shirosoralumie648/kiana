## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-config` 已依赖 `tokio`、`kiana-core`、`kiana-json`、`chrono`、`libc`；`tokio` 的 `test-util` 已是 dev-dependency。`notify` 不新增——需要句柄类型时用 `kiana_core::fs_watch::WatchHandle`。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；`tests/doctor.rs` 的 `checks.len() == 12` 改为 13 是接口变化所需，原有 12 项的断言与下标必须原样保留。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；不得直接 `serde_json::to_string`。事件行与 heartbeat 用 `to_json()` 构造固定键序，测试用 `line == stringify(&parse(line))` 锁定。
- 单线程事件循环：watcher 不引入 `Rc`/`RefCell` 跨线程共享；`run` 仅用 `tokio` 原语。`start` 是同步函数，不做 I/O 阻塞等待（加载基线与写 heartbeat 除外）。
- 取消用 `CancellationToken`：`run` 必须在 `cancel.cancelled()` 时尽快返回，不轮询取消状态。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`kiana-coding-agent` 的进程级测试沿用现有 Workspace 的 `env_clear` 模式。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - 新增 `crates/kiana-config/src/settings/watch.rs`
  - 新增 `crates/kiana-config/tests/config_watch.rs`
  - 修改 `crates/kiana-config/src/settings/mod.rs`（只加 `pub mod watch;`）
  - 修改 `crates/kiana-config/src/settings/storage.rs`（只加 D4 埋点）
  - 修改 `crates/kiana-core/src/fs_watch.rs`（只加 `WatchHandle` 别名）
  - 修改 `crates/kiana-coding-agent/src/doctor.rs`
  - 修改 `crates/kiana-coding-agent/tests/doctor.rs`（更新计数并追加用例）
  - 如需更新 `docs/plans/slices/WP03-S6_result.md`，只写报告本身。
- 新增文件必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-core
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config --test config_watch --test config_audit --test settings_versioning --test settings_write_path --test config_write
cargo nextest run -p kiana-coding-agent --test doctor --test config_audit_cli --test config_settings_cli --test config_rollback_cli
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

- 若某个进程级测试因沙箱限制（本地 TCP、`bwrap`、`unshare`、`notify` 的 inotify 限制）失败，记录失败的命令与原因并继续，Claude 会在沙箱外复跑；不要因此改测试或放宽断言。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。
- 时序敏感用例：断言上界一律留 ≥2 倍余量，禁止用「刚好等于窗口」的下界；等待类断言用循环轮询 + 总超时，不用固定 `sleep` 后一次性断言。

## 完成定义

- `watch.rs` 的 `Debouncer`、`InternalWrites`、`ConfigChange`、`SettingsWatcher`、heartbeat 按 D1–D6 实现；常量可被 S7 复用。
- `storage.rs` 的唯一埋点覆盖所有写盘入口，内部写被抑制且不吞后续外部改动（含符号链接场景）。
- AC19/AC20/AC21/AC24 的测试名全部落地，语义按第 1 节 A–G。
- doctor 的 `config.watch` 检查与 `--json` 输出按 D7 实现，`WARN` 不改变退出码。
- 既有测试全部通过；`tests/doctor.rs` 只做接口变化所需的计数更新。
- 报告六节齐全，末尾含 `git status --short` 一行。
