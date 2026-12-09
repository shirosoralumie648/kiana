# Slice W9-S4: `kiana-env` — 清零 Clippy `-D warnings` + `src/sys/windows.rs` 纯结构拆分（全 crate 清零超标文件）

## 背景与范围
- 负责 crate：`crates/kiana-env`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-env/src/sys/windows.rs` 存在既有未提交本地改动（`M crates/kiana-env/src/sys/windows.rs`），**必须基于磁盘当前最新内容拆分，100% 保留全部 Win32 API 安全边界、ConPTY/进程组逻辑与注释，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string`。

## 必须完成的 2 项具体任务

### 任务 1：清零 `kiana-env --bins` 全部 Clippy `-D warnings` 告警（6 处）
- 修复 `crates/kiana-env/src/pty/mod.rs`（294–295 行）、`src/watch/native.rs`（24、182 行）、`src/watch/scan.rs`（286 行）、`src/watch/mod.rs`（393 行）的 6 处 `clippy::doc_lazy_continuation`（规范化 doc 注释列表缩进），确认 `cargo clippy -p kiana-env --bins --no-deps -- -D warnings` **退出码 0（零警告）**！

### 任务 2：纯结构拆分 `crates/kiana-env/src/sys/windows.rs`（840 行 → 子模块目录）
- 将 `crates/kiana-env/src/sys/windows.rs` 转为目录模块 `crates/kiana-env/src/sys/windows/`（删除旧单文件，创建 `mod.rs` 及按职责拆分的清晰子模块，内联测试迁至 `tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件），每个生产函数 ≤ **120 行**（拆分后检查整个 `crates/kiana-env/src/` 无任何 >600 行生产文件！）；
  - 100% 保持 `sys::windows::*` 对外与 `pub(crate)` 签名不变；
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
cargo clippy -p kiana-env --bins --no-deps -- -D warnings
cargo nextest run -p kiana-env --bin kiana-env --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S4_result.md`。
