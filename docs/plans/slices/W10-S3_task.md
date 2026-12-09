# Slice W10-S3: `kiana-permissions` — 清零 Clippy `-D warnings` + `src/command.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-permissions`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-permissions/src/{command.rs,request.rs,shell.rs}` 存在既有未提交本地改动，**必须基于磁盘当前最新内容修改与拆分，100% 保留全部安全判定与既有修复，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的 2 项具体任务

### 任务 1：清零 `kiana-permissions` 全部 Clippy `-D warnings` 告警
- 修复 Wave 6 报告已定位的 7 处诊断（`command.rs:2859,2915`、`request.rs:917,923`、`shell.rs:1439` 的 `collapsible_if`，`mode.rs:108` 的测试 `serde_json::to_string` 改走 `kiana_json`，`shell.rs:2127` 的 `bool_comparison`），使 `cargo clippy -p kiana-permissions --all-targets --no-deps -- -D warnings` **退出码 0（零警告）**！

### 任务 2：纯结构拆分 `crates/kiana-permissions/src/command.rs`（4,115 行 → 子模块目录）
- 将 `crates/kiana-permissions/src/command.rs` 转为目录模块 `crates/kiana-permissions/src/command/`（删除旧单文件，创建 `mod.rs` 及按职责拆分的清晰子模块，内联测试迁至 `tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_permissions::command::*` 与 `kiana_permissions::*` 公开及 `pub(crate)` 签名、命令白名单/危险命令分类语义完全不变；
  - 零 `rustfmt` 差异、零 `rustdoc` 断链警告、零 Clippy 告警。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-permissions -- --check
cargo check -p kiana-permissions --all-targets
cargo clippy -p kiana-permissions --all-targets --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-permissions --no-deps
cargo nextest run -p kiana-permissions --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W10-S3_result.md`。
