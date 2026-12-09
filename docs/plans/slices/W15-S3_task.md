# Slice W15-S3: `kiana-sdk` — 清零 2 项 P0 (`SDK-001/002`) + 云端/Mesh 契约安全加固 (`SDK-004/005`)

## 背景与范围
- 负责 crate：`crates/kiana-sdk`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 满足 `check_wasm_portability.py --strict-all` 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-sdk.md`（重点 `SDK-001/002/004/005`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`SDK-001` [P0]：隔离 `read_stdout` 权限回调 panic 与读错误联动终止，彻底杜绝 `Query` 永久死锁**
   - 核查 `src/process.rs`：将用户 `PermissionHandler::decide` 包装在 `futures::FutureExt::catch_unwind(AssertUnwindSafe(...))`（或独立任务处理 `JoinError`），回调 panic 时自动返回 `ControlResponse::Error` 给子进程拒绝本次调用而不拖垮读循环；
   - 在 watcher 中 `tokio::select!` 同时监控 `stdout_task` 异常结束与子进程退出，读错误立即联动终止并向调用方返回明确错误，绝不挂起！
2. **`SDK-002` [P0]：修复 `KianaSession::close()` 与 ADR-018 退出码契约冲突**
   - 在 `close_with_timeouts` 中区分“已收到 `end_session` 成功响应且退出码为 `0` 或与最后交付的 `ResultObject.is_error() == true` 一致的 `1`（无信号终止、无读错误）”与真正异常退出，优雅关闭返回 `Ok(())` 而不再误报 `SdkError::Exit`！
3. **`SDK-004`/`005` [P1]：云端/Mesh 契约安全加固与强类型选项扩展**
   - `src/gateway.rs`：强制 `https://`（仅显式 loopback 允许开发期 `http://`），禁止在 `to_json` 泄露明文 Bearer；
   - `src/mesh.rs`：拒绝 Windows UNC / VerbatimUNC 路径与尾部 `.`/空格，校验帧大小与 Step-Up 常量时间比较与最大尝试次数限制；
   - 在 `KianaOptions` 补齐常用会话选项（向后兼容默认字段）并复用 `kiana_headless_protocol::event::StreamEvent` 类型化事件适配。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-sdk -- --check
cargo check -p kiana-sdk --all-targets
cargo check -p kiana-sdk --target x86_64-pc-windows-msvc
cargo clippy -p kiana-sdk --all-targets --no-deps -- -D warnings
cargo nextest run -p kiana-sdk --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S3_result.md`。
