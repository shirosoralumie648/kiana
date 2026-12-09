# Slice W7-P6: `kiana-env` — `src/exec.rs` 纯结构拆分（Linux + Windows 交叉校验）

## 背景与范围
- 负责 crate：`crates/kiana-env`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-env/src/exec.rs` 当前工作区存在既有未提交本地改动（`M crates/kiana-env/src/exec.rs`），**必须基于磁盘上当前最新内容进行拆分，100% 保留全部既有修改、跨平台 `cfg(unix)` / `cfg(windows)` 分支、子进程安全边界与注释，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-env/src/exec.rs`（976 行 → 子模块目录）
- 将 `crates/kiana-env/src/exec.rs` 转为目录模块 `crates/kiana-env/src/exec/`（删除旧单文件 `src/exec.rs`，创建 `src/exec/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 提取到 `src/exec/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_env::exec::*` 与 `kiana_env::*` 公开及 `pub(crate)` 签名、跨平台编译与运行语义完全不变；
  - 同时通过 Linux 全目标检查与 `x86_64-pc-windows-msvc` 交叉编译检查（零警告！）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-env -- --check
cargo check -p kiana-env --all-targets
cargo check -p kiana-env --target x86_64-pc-windows-msvc
cargo clippy -p kiana-env --lib --bins -- -D warnings
cargo nextest run -p kiana-env --lib exec --test-threads 4
python3 scripts/check_architecture.py --check-ratchet
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-P6_result.md`。
