## 硬性约束

- **不升级、不新增依赖**：`Cargo.toml`/`Cargo.lock` 不得有任何变化。`kiana-hooks` 与 `kiana-session` 现有依赖足够；`tempfile`/`serde_json` 已是 dev-dependency。
- **禁止用 `cargo fmt` 修改文件**，只能 `cargo fmt --check -p <crate>`；不要为了通过检查而重排无关代码。
- 不修改 `reference_project/`、`CLAUDE.md`、`ARCHITECTURE.md`、`docs/implementation/`、`docs/plans/`、`schemas/`。
- 不删除既有测试、不加 `#[ignore]`、不放宽既有断言。`HookEvent::ALL` 从 10 变 11 是接口变化；任何依赖长度的既有测试按新契约更新，其余断言原样保留。
- 写入磁盘、输出给模型或进入协议流的 JSON 必须走 `kiana-json`；本切片的 stdin 序列化沿用 `HookInput::to_json_string()`（内部已走 `kiana_json::stringify`），不要改为 `serde_json::to_string`。
- 单线程事件循环：本切片不引入线程或 `spawn`；hooks 的 command/HTTP 执行路径不变。
- 取消用 `CancellationToken`：本切片不新增取消点。
- 测试不得在 `ENV_LOCK` 之外改进程环境变量；`hooks_integration` 与 `hooks_wiring` 的既有约定不变。
- 不执行 `git commit`/`git push`/`git stash`/`git reset`；所有变更留在工作区。
- 本切片允许改动的文件仅限：
  - `crates/kiana-hooks/src/event.rs`
  - `crates/kiana-hooks/src/input.rs`
  - `crates/kiana-hooks/src/runner.rs`
  - `crates/kiana-hooks/src/lib.rs`（仅导出与文档）
  - `crates/kiana-hooks/tests/hooks_integration.rs`
  - `crates/kiana-session/src/agent_session/setup.rs`
  - `crates/kiana-session/tests/hooks_wiring.rs`
  - `docs/plans/slices/WP03-S7a_result.md`（报告本身）
- 新增测试必须是纯新增；修改文件里不得顺手重构无关代码。若确需越界，在报告第 4 节说明理由与必要性。

## 构建与自检

所有 cargo 命令先设置：

```bash
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
```

按顺序执行并把原始结果贴进报告：

```bash
cargo check -p kiana-hooks
cargo check -p kiana-session
cargo nextest run -p kiana-hooks
cargo nextest run -p kiana-session --test hooks_wiring --test permissions_integration
cargo fmt --check -p kiana-hooks
cargo fmt --check -p kiana-session
cargo clippy -p kiana-hooks
cargo clippy -p kiana-session
git diff --stat
git status --short
```

说明：

- 若 `hooks_integration` 的进程组/超时用例因沙箱限制失败，记录失败的命令与原因并继续；不要因此改测试或放宽断言。
- 已知 flake：`kiana-interactive import_reports_a_missing_file_as_a_non_fatal_error`（本切片不涉及）；如遇其他时序失败，先重试两次并如实记录。
- 不要运行 `cargo test --workspace`（体积与耗时）；全量门禁由 Claude 执行。
- `Cargo.lock` 必须保持不变：`git status --short` 中出现 `Cargo.lock` 即为失败。

## 完成定义

- `HookEvent::ConfigChange` 的 8 个谓词取值与 D1 表格逐项一致；`ALL` 为 11 项且 ConfigChange 在末尾。
- `HookInput.file_path`/`with_file_path`/`POLICY_SETTINGS_SOURCE` 按 D2 实现，`matcher_subject` 支持 ConfigChange。
- `HookSource::Policy` 按 D3 实现，`build_hook_runner` 按 D5 加载 System/Managed/Enterprise 三层。
- runner 的降级按 D4 实现：仅 `ConfigChange` + `source == "policy_settings"` + 非 Passthrough 时生效，`reason` 清空，恰一条 warning。
- A–D 的测试名全部落地并通过；既有 hooks 与 session 测试全部通过。
- 报告六节齐全（目标与结论、变更清单、验证结果、越界与取舍说明、遗留问题、`git status --short`），末尾附 `git status --short` 一行。
