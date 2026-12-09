# Slice W14-S9: `kiana-lsp` — 升级原生 `Send + Sync` (`LSP-007`) + Push/Pull 诊断、自动发现、握手退出与环境安全净化 (`LSP-001~006`)

## 背景与范围
- 负责 crate：`crates/kiana-lsp`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-lsp.md`（重点 `LSP-001`~`007`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`LSP-007` [P1 · 架构解阻核心]：将 `kiana-lsp` 升级为原生 `Send + Sync`**
   - 将 `src/client.rs`、`src/manager.rs` 及内部传输中的 `Rc`/`RefCell`/`Cell`/`spawn_local` 全面替换为 `Arc`/`Mutex`/`RwLock`/`AtomicU64`/`tokio::spawn`；
   - 添加编译期断言单测 `fn assert_send_sync<T: Send + Sync>() {}` 锁定 `LspClient` 与 `LspServerManager` 原生实现 `Send + Sync`（在 `LocalSet` 与多线程 Runtime 上均可零成本运行，为 Wave 17 `kiana-tools` 拔除独立 OS 线程+嵌套 Runtime 桥接铺路！）；
   - 保持全部既有公开 API 签名与行为兼容（确保下游 `kiana-tools` 零编译回归）。
2. **`LSP-001`/`002`/`003` [P1]：补齐 Push/Pull 诊断、握手退出协议与文档同步**
   - 在 `LspClient` 内部新增按 URI 索引的 `DiagnosticStore`（自动消费 `textDocument/publishDiagnostics` 通知并支持 Pull `textDocument/diagnostic`）；
   - 为 `LspServerConfig` 增加可选 `initialization_options` / `settings`（默认 `None` 向后兼容），握手时声明 `publishDiagnostics` 与 `textDocument.synchronization` 能力，响应服务端 `workspace/configuration` 反向请求，在 `exit` 后关闭 stdin 防止关停必超时；
   - 暴露 `close_document` (`didClose`) / `save_document` (`didSave`) 并缓存 `(mtime, size)` 跳过未变更文件重复读盘。
3. **`LSP-004`/`005`/`006` [P1]：内置语言服务器自动发现、重启退避与加载器环境变量净化**
   - 新增内置语言服务器预设目录（Rust `rust-analyzer`、TS/JS `typescript-language-server`、Python `pyright-langserver`/`basedpyright-langserver`、Go `gopls`）+ `root_markers` 自动探测辅助；
   - 将 `max_restarts`（默认 3）与可配 `startup_timeout` 纳入 `LspServerConfig`，并行可中断 `shutdown_all()`；
   - 在 `LspClient::start` 注入环境前强制剥离加载器/解释器注入变量黑名单（`LD_PRELOAD`、`LD_LIBRARY_PATH`、`LD_AUDIT`、`DYLD_INSERT_LIBRARIES`、`DYLD_LIBRARY_PATH`、`NODE_OPTIONS`、`NPM_CONFIG_NODE_OPTIONS`、`BASH_ENV`、`ENV`、`PYTHONSTARTUP`、`RUSTC_WRAPPER`）并附安全单测！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-lsp -- --check
cargo check -p kiana-lsp --all-targets
cargo clippy -p kiana-lsp --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-lsp --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S9_result.md`。
