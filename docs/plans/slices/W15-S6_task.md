# Slice W15-S6: `kiana-core` — 清零 2 项 P0 (`CORE-001/002`) + 统一 `File::try_lock()`/跨平台进程 (`CORE-004`) + **`syntect` 替换 6.3K highlight.js (`CORE-006`)**

## 背景与范围
- 负责 crate：`crates/kiana-core`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`syntect = "=5.3.0"` `default-fancy` 纯 Rust 版已预置在本 crate 依赖中）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-core.md`（重点 `CORE-001/002/003/004/006`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`CORE-001` [P0]：修复 HTTP/TLS 调度器配置擦除与 fail-open 降级**
   - 确保 `configure_http_dispatcher(timeout_ms)` 保留当前槽位已配置的 `TlsOptions`（不再重置覆盖为 `default()`）；
   - 取消 `redirect_manual_http_client` 独立 `LazyLock`，使其与主槽位共享自定义 CA/mTLS 与代理配置；
   - 修复代理/TLS 解析异常时的 fail-open 静默降级（非法 TLS 凭据/代理配置明确返回结构化错误而非静默退回裸直连）；修复加密私钥检测不依赖粗糙 `b"ENCRYPTED"` 子串误判。
2. **`CORE-002` [P0]：将 `output_guard` 升级为 Unix `dup2` fd 级不可绕过 stdout 保护 + 有界队列（消除 `exit(1)`）**
   - 在 Unix 上用 `dup(STDOUT_FILENO)` 保存真实协议 fd，再 `dup2(STDERR_FILENO, STDOUT_FILENO)` 将整个进程的 fd 1 重定向至 stderr，彻底杜绝任何库/C 代码/JS 扩展绕过 `output_guard` 污染协议 stdout；
   - 将无界 `mpsc::channel()` 替换为有界队列防止 OOM；移除后台写线程中的粗暴 `std::process::exit(1)` 与持锁 `10ms` 无限睡眠，改为明确错误状态回报！
3. **`CORE-003`/`004` [P1]：统一 Rust 1.97 `File::try_lock()`、跨平台 `pid_exists` 与 ArtifactStore GC**
   - 将 `src/file_lock.rs` 统一改为标准库 `std::fs::File::try_lock()`（消除手动 `unsafe libc::flock` 与 Windows 崩溃死锁），补齐 `acquire_with_timeout`；
   - 补齐 `src/process.rs` 的跨平台 `pid_exists` / `process_start_time`（macOS `proc_pidinfo`、Windows `OpenProcess` 不再恒返 `true`！）；
   - 为 `ArtifactStore` 增加策略化 GC 淘汰辅助（按 TTL/字节上限清理旧目录与孤儿 `.tmp-*`），修复 `ensure_within` 规范化防符号链接绕过。
4. **`CORE-006` [P1 · 架构大瘦身]：用纯 Rust `syntect` 替换 6,304 行残缺 highlight.js 10.7.3**
   - 将 `crates/kiana-core/src/syntax_highlight.rs` 重构为基于 `syntect`（`SyntaxSet::load_defaults_newlines()`）的精简适配器（≤ 550 行！），支持单行超长与总行数熔断防卡死，大幅扩充真实语法高亮语言覆盖面（Rust/TS/JS/Python/Go/YAML/TOML/JSON/SQL/Markdown/HTML/CSS/Bash 等），同时保持所有既有公开函数签名与外部调用方（`kiana-theme`/`kiana-interactive`/`kiana-export`）100% 兼容通过！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-core -- --check
cargo check -p kiana-core --all-targets
cargo clippy -p kiana-core --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-core --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S6_result.md`。
