# Slice W7-P5: `kiana-hooks` — `src/config.rs` 纯结构拆分（全 crate 清零超标大文件）

## 背景与范围
- 负责 crate：`crates/kiana-hooks`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-hooks/src/config.rs`（767 行 → 子模块目录）
- 将 `crates/kiana-hooks/src/config.rs` 转为目录模块 `crates/kiana-hooks/src/config/`（删除旧单文件 `src/config.rs`，创建 `src/config/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 提取到 `src/config/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**（拆分后 `crates/kiana-hooks` 全 crate 无任何 >600 行生产文件！）；
  - 100% 保持 `kiana_hooks::config::*` 与 `kiana_hooks::*` 公开及 `pub(crate)` 签名、配置解析与报错行为不变；
  - 零 `rustfmt` 差异、零 `rustdoc` 断链警告、零 Clippy 警告。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-hooks -- --check
cargo check -p kiana-hooks --all-targets
cargo clippy -p kiana-hooks --all-targets -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-hooks --no-deps
cargo nextest run -p kiana-hooks --test-threads 4
python3 scripts/check_architecture.py --check-ratchet
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-P5_result.md`。
