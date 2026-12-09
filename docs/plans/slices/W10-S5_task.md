# Slice W10-S5: `kiana-mcp` — `src/oauth/provider.rs` 纯结构拆分 + `--lib` Clippy `-D warnings` 清零

## 背景与范围
- 负责 crate：`crates/kiana-mcp`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-mcp/src/oauth/provider.rs` 存在既有未提交本地改动（`M crates/kiana-mcp/src/oauth/provider.rs`），**必须基于磁盘当前最新内容拆分，100% 保留全部 OAuth 认证状态机、安全校验与注释，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string`。

## 必须完成的 2 项具体任务

### 任务 1：纯结构拆分 `crates/kiana-mcp/src/oauth/provider.rs`（2,165 行 → 子模块目录）
- 将 `crates/kiana-mcp/src/oauth/provider.rs` 转为目录模块 `crates/kiana-mcp/src/oauth/provider/`（删除旧单文件，创建 `mod.rs` 及按职责拆分的清晰子模块，内联测试迁至 `tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_mcp::oauth::provider::*` 与 `kiana_mcp::*` 公开及 `pub(crate)` API 不变。

### 任务 2：清零 `kiana-mcp --lib` 全部 Clippy `-D warnings` 告警
- 检查并清零 `cargo clippy -p kiana-mcp --lib --no-deps -- -D warnings` 报告的全部告警（Wave 7 报告仅有约 6 条既有警告），使之 **退出码 0（零警告）**！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-mcp -- --check
cargo check -p kiana-mcp --all-targets
cargo clippy -p kiana-mcp --lib --no-deps -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-mcp --no-deps
cargo nextest run -p kiana-mcp --lib oauth --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```
（注：沙箱内禁止本机 TCP bind，如个别 OAuth callback 监听用例受沙箱限制请如实记录，主控会在宿主机全量复跑。）

完成后将详细的中文结果报告写入 `docs/plans/slices/W10-S5_result.md`。
