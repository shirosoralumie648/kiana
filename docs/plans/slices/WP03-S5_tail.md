## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-config` 已依赖 `kiana-core`（`FileLock`）、`kiana-json`、`chrono`、`sha2`、`libc`、`tempfile`；不需要新增。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言；既有测试因 schema 变化必须改写时，字段一一对应、强度不降。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`（`stringify`、`format_js_number`、`sort_js_keys`）；不得直接 `serde_json::to_string`。审计行的键序由构造顺序决定，测试用 `line == stringify(&parse(line))` 锁定。
- 单线程事件循环：不要把 `Rc`/`RefCell`/`spawn_local` 改造成多线程；`AuditLock` 的等待用 `std::thread::sleep`（同步函数内），不要引入 tokio runtime。
- 取消用 `CancellationToken`：迁移/回滚的取消语义与检查点不变。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`kiana-coding-agent` 的进程级测试沿用现有 Workspace 的 `env_clear` 模式。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - 新增 `crates/kiana-config/src/settings/audit.rs`
  - 新增 `crates/kiana-config/tests/config_audit.rs`
  - 新增 `crates/kiana-coding-agent/tests/config_audit_cli.rs`
  - 修改 `crates/kiana-config/src/settings/mod.rs`
  - 修改 `crates/kiana-config/src/settings/versioning.rs`
  - 修改 `crates/kiana-config/src/settings/storage.rs`
  - 修改 `crates/kiana-config/tests/settings_versioning.rs`
  - 修改 `crates/kiana-coding-agent/src/cli/settings_command.rs`
  - 修改 `crates/kiana-coding-agent/src/doctor.rs`
  - 修改（追加用例）`crates/kiana-coding-agent/tests/doctor.rs`
  - 修改 `crates/kiana-coding-agent/tests/config_rollback_cli.rs`
  - 如需更新 `docs/plans/slices/WP03-S5_result.md`，只写报告本身。
- 新增文件必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-config
cargo check -p kiana-coding-agent
cargo nextest run -p kiana-config --test config_audit --test settings_versioning --test settings_write_path --test config_write
cargo nextest run -p kiana-coding-agent --test config_audit_cli --test config_rollback_cli --test doctor --test config_settings_cli
cargo fmt --check -p kiana-config
cargo fmt --check -p kiana-coding-agent
cargo clippy -p kiana-config
cargo clippy -p kiana-coding-agent
git diff --stat
git status --short
```

说明：

- 若某个进程级测试因沙箱限制（本地 TCP、`bwrap`、`unshare`）失败，记录失败的命令与原因并继续，Claude 会在沙箱外复跑；不要因此改测试。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。

## 完成定义

- 审计行 schema、脱敏、锁与降级语义按第 1 节 D1–D5 实现，测试锁定字段与字节格式。
- CLI 的 stderr 告警、拒绝审计、`--json` stdout 不变均有测试。
- doctor 的 `config.audit` 检查与 `--json` 输出按 D7 实现，`WARN` 不改变退出码。
- 既有审计断言全部改写到新 schema 且强度不降；其余既有测试全部通过。
- 报告六节齐全，末尾含 `git status --short` 一行。
