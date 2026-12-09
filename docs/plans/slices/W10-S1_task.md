# Slice W10-S1: `kiana-core` — `frontmatter.rs` 纯结构拆分 + Clippy `-D warnings` 清零

## 背景与范围
- 负责 crate：`crates/kiana-core`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 2 项具体任务

### 任务 1：纯结构拆分 `crates/kiana-core/src/frontmatter.rs`（4,160 行 → 子模块目录）
- 将 `crates/kiana-core/src/frontmatter.rs` 转为目录模块 `crates/kiana-core/src/frontmatter/`（删除旧单文件，创建 `mod.rs` 及按职责拆分的清晰子模块，内联测试迁至 `tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_core::frontmatter::*` 与 `kiana_core::*` 公开及 `pub(crate)` API、YAML/frontmatter 解析行为与错误文案不变。

### 任务 2：清零 `kiana-core --lib` 全部 Clippy `-D warnings` 与 Rustdoc 告警
- 检查并修复 `crates/kiana-core` 的全部 Clippy `-D warnings` 诊断（`--lib --no-deps -- -D warnings` 退出码 0）与 `RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-core --no-deps`（退出码 0）！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-core -- --check
cargo check -p kiana-core --all-targets
cargo clippy -p kiana-core --lib --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-core --no-deps
cargo nextest run -p kiana-core --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W10-S1_result.md`。
