# Slice W7-P8: `kiana-mcp` — `src/transports/streamable_http.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-mcp`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-mcp/src/transports/streamable_http.rs` 当前工作区存在既有未提交本地改动（`M crates/kiana-mcp/src/transports/streamable_http.rs`），**必须基于磁盘上当前最新内容进行拆分，100% 保留全部既有修改、SSE/HTTP 传输协议语义、重连/会话头处理与注释，严禁回退或丢失**！
- **严禁**引入新依赖；**严禁**使用 `serde_json::to_string` / `to_string_pretty` / `to_vec` / `to_writer`。

## 必须完成的任务：纯结构拆分 `crates/kiana-mcp/src/transports/streamable_http.rs`（2,270 行 → 子模块目录）
- 将 `crates/kiana-mcp/src/transports/streamable_http.rs` 转为目录模块 `crates/kiana-mcp/src/transports/streamable_http/`（删除旧单文件 `streamable_http.rs`，创建 `streamable_http/mod.rs` 及按职责拆分的清晰子模块；内联 `#[cfg(test)] mod tests` 提取到 `streamable_http/tests.rs`）。
- 严格遵守架构红线：
  - 每个新建生产 `.rs` 文件 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_mcp::transports::streamable_http::*` 与 `kiana_mcp::*` 公开及 `pub(crate)` 签名、传输语义与测试行为不变；
  - 零 `rustfmt` 差异、零 `rustdoc` 断链警告、拆分文件零 Clippy 诊断。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-mcp -- --check
cargo check -p kiana-mcp --all-targets
RUSTDOCFLAGS="-D warnings" cargo doc -p kiana-mcp --no-deps
cargo nextest run -p kiana-mcp --lib streamable_http --test-threads 4
python3 scripts/check_architecture.py --check-ratchet
```
（注：沙箱内禁止本机 TCP bind，如涉及真实监听的用例受沙箱限制请在报告中如实记录，主控会在宿主机复跑。）

完成后将详细的中文结果报告写入 `docs/plans/slices/W7-P8_result.md`。
