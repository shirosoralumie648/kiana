# Slice W14-S5: `kiana-codemode` — 清零 3 项 P0 (`CODEMODE-01/02/03`) + 分离 epoch 中断与解除 `LocalSet` 同步编译阻塞 (`CODEMODE-04/05/06/07`)

## 背景与范围
- 负责 crate：`crates/kiana-codemode`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-codemode.md`（重点 `CODEMODE-01`~`07`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`CODEMODE-01` [P0]：消除双重硬编码 300 秒超时击杀**
   - 修正 `src/runtime/execution/sandbox.rs:390`：`timeout_ms: options.timeout_ms.unwrap_or(f64::INFINITY)`（遵守确定性 `start()` 在 `timeout_ms: None` 时无截止时间契约）；
   - 移除 `src/runtime/vm/session.rs:93` 硬编码的 300s `Instant` 墙钟截止时间，仅由宿主状态机或显式传入超时驱动终止。
2. **`CODEMODE-02` [P0]：消除 VM 内存分配失败时将工具结果静默篡改为 `undefined`**
   - 将 `Exports::new_string` 与 `Exports::write_c_string` 改为返回 `Result<i32, Failure>`，严格校验长度 `i32::try_from`、非零指针、`memory.write` 与非零 JS 句柄；
   - 在 `Session::apply` 与 `Session::eval_prelude` 中传播 `Failure`（彻底杜绝返回 `undefined` 静默篡改！）。
3. **`CODEMODE-03` [P0]：消除不可信 Schema `$ref` 与 worker 准入回调中的 `panic!`**
   - 将 `src/declarations.rs::decode_uri_component` 改为返回 `Option<String>`，畸形百分号转义/非法 UTF-8 时安全返回 `None` 并渲染 `"unknown"`，绝不对不可信输入 `panic!`；
   - 清理 worker 准入回调中的 `panic!` 控制流，改为返回类型化错误；新增恶意 `$ref` fuzz/红队单测！
4. **`CODEMODE-04`/`05`/`06`/`07` [P1]：解耦 epoch 墙钟中断、解除 `LocalSet` 同步阻塞与预算封顶**
   - 将 `epoch_deadline_callback` 与有副作用的确定性 `should_interrupt` 步数计数分离（独立 `force_stop: Arc<AtomicBool>`）；
   - 将 `load_quickjs_wasm` 提供异步非阻塞路径（`spawn_blocking`）并把 `start_vm`/`deliver` 的异步等待改为 `tokio::sync::oneshot`（不阻塞 Tokio 线程）；
   - 将 `max_concurrent_calls` / `max_total_calls` 提升为可配置项且超限时返回清晰 `ToolCallLimitExceeded` 而非误报 `BridgeError`；为 `SchemaContext` 增加渲染期工作量预算与默认 `DEFAULT_OUTPUT_SCHEMA_MAX_CHARS = 16_000` 防止 `$ref` DAG 扇出放大！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-codemode -- --check
cargo check -p kiana-codemode --all-targets
cargo clippy -p kiana-codemode --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-codemode --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S5_result.md`。
