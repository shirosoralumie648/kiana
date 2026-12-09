# Slice W11-S3: `kiana-desktop-core` — 补齐同步/远控状态桥接与 Clippy/Rustdoc 零警告验收

## 背景与范围
- 负责 crate：`crates/kiana-desktop-core`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**；零新增外部依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`；统一走 `kiana_json`。

## 必须完成的任务
1. 在 `crates/kiana-desktop-core/src/mesh_bridge.rs`（或新建 sibling 模块 `src/sync_status.rs` ≤ 300 行，导出自 `lib.rs`）中补齐桌面端对**双层配置同步（`kiana_config::config_sync_engine`）、设备配对审批状态、临时会话倒计时与一键踢出状态快照**的结构化投影与 `kiana_json::js_object::stringify` 序列化（供 Tauri 前端和 `desktop/ui` 消费，强制脱敏任何凭据/本机绝对路径），并新增集成测试 `crates/kiana-desktop-core/tests/sync_status.rs`。
2. 核验 `kiana-desktop-core` 所有生产文件 ≤ 600 行、单函数 ≤ 120 行，且 `cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings` 与 `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps` 均零警告！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-desktop-core -- --check
cargo check -p kiana-desktop-core --all-targets
cargo clippy -p kiana-desktop-core --all-targets --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-desktop-core --no-deps
cargo nextest run -p kiana-desktop-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W11-S3_result.md`。
