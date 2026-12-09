# Slice W9-S1: `kiana-ai` — 清零 Clippy `-D warnings` + `api/bedrock_converse_stream.rs` 纯结构拆分

## 背景与范围
- 负责 crate：`crates/kiana-ai`（**严禁修改任何其他 crate 或 `Cargo.toml`/`Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **重要**：`crates/kiana-ai/src/api/bedrock_converse_stream.rs` 当前存在既有未提交本地改动（`M crates/kiana-ai/src/api/bedrock_converse_stream.rs`），**必须基于磁盘上当前最新内容拆分，100% 保留全部既有修复、SigV4/EventStream 协议语义与注释，严禁回退或丢失**！
- **严禁**新增外部 Cargo 依赖；**严禁**在任何生产代码新增 `serde_json::to_string`。

## 必须完成的 2 项具体任务

### 任务 1：清零 `kiana-ai` `build.rs` 的 3 处 Clippy `disallowed_methods` 阻塞告警
- 当前 `crates/kiana-ai/build.rs` 第 279、344、568 行调用 `serde_json::to_string`，在 `cargo clippy --workspace --lib --bins -- -D warnings` 下阻塞所有依赖 `kiana-ai` 的 20+ 个下游 crate！
- 因为 `build.rs` 运行在构建期且 `[build-dependencies]` 不引入 `kiana-json`（且本切片不改 `Cargo.toml`/`Cargo.lock`），请在这 3 处精准添加 `#[allow(clippy::disallowed_methods, reason = "build.rs only depends on serde_json in [build-dependencies]")]`（或替换为等价无外部依赖构建脚本辅助，优先精确 `#[allow]` 保持构建产物逐字节一致！）。
- 同时修复 `kiana-ai --lib --bins` 下可能出现的其他任何 Clippy `-D warnings` 告警，确保 `cargo clippy -p kiana-ai --lib --bins --no-deps -- -D warnings` **退出码 0（零警告）**！

### 任务 2：纯结构拆分 `crates/kiana-ai/src/api/bedrock_converse_stream.rs`（5,222 行 → 子模块目录）
- 将 `crates/kiana-ai/src/api/bedrock_converse_stream.rs` 转为目录模块 `crates/kiana-ai/src/api/bedrock_converse_stream/`（删除旧单文件，创建 `mod.rs` 及按职责拆分的清晰子模块，内联测试迁至 `tests.rs`）。
- 严格遵守架构红线：
  - 所有新建生产子模块（含 `mod.rs`）均 ≤ **600 行**（不含纯测试文件 `tests.rs`），每个生产函数 ≤ **120 行**；
  - 100% 保持 `kiana_ai::api::bedrock_converse_stream::*` 公开与 `pub(crate)` API、Bedrock SigV4 / EventStream 协议行为不变；
  - 零 `rustfmt` 差异，零 Clippy 诊断，零 `serde_json::to_string`。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-ai -- --check
cargo check -p kiana-ai --all-targets
cargo clippy -p kiana-ai --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-ai --lib bedrock --test-threads 4
cargo nextest run -p kiana-ai --test bedrock_converse_stream --test upstream_gateway --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```
（注：如 `bedrock_converse_stream` 集成测试中个别依赖外部环境变量/AWS 网络用例按既有规则跳过，请在报告中客观记录。）

完成后将详细的中文结果报告写入 `docs/plans/slices/W9-S1_result.md`。
