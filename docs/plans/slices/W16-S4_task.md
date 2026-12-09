# Slice W16-S4: `kiana-config` — 清零 3 项安全/跨平台 P0 (`CFG-01/02/03`) + 标准文件锁 (`CFG-04`) + `CacheWarmer` 经济止损 (`CFG-05`)

## 背景与范围
- 负责 crate：`crates/kiana-config`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；Windows target 下已预置 `windows-sys` 且已开启 `Win32_Security_Credentials` 特性！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-config.md`（重点 `CFG-01`~`06`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`CFG-01` [P0 · `!command` 沙箱逃逸与 LocalSet 阻塞清零]**：
   - 在 `src/resolve_config_value.rs` 引入显式信任策略 `CommandExecutionPolicy`：严禁未受信任的项目层/本地层执行 `!command`，仅受信任来源（`User`/`Managed`/`Enterprise`）且在受控参数下执行；
   - 取消无限制进程级永久明文缓存（改为带 TTL/清理与 `clear_secret` 擦零），支持异步非阻塞执行与取消超时，不阻塞 `LocalSet` 主线程！
2. **`CFG-02` [P0 · 企业/MDM 策略层优先级倒置与 Fail-Open 清零]**：
   - 核查 `src/settings/layers.rs`：确保 `Managed` / `Enterprise` 管理员策略层的强制键拥有最高优先级，绝不允许下层 `User`/`Project`/`Local`/`CliFlag`/`Session` 静默覆写管理员安全策略；
   - 修复 MDM 探测/校验失败时 Fail-Open 整层丢弃漏洞：探测或 schema 校验失败必须走 **Fail-Closed**（保留拒绝限制与诊断错误，绝不放开限制！）；新增 MDM Fail-Closed 红队测试！
3. **`CFG-03` [P0 · Windows 钥匙串与 macOS 4 KiB 硬上限修复]**：
   - 在 `src/auth/keyring/` 补齐 Windows 原生系统钥匙串后端（`#[cfg(windows)]` 使用 `windows_sys::Win32::Security::Credentials::{CredReadW, CredWriteW, CredDeleteW}`）；
   - 修复 macOS `security` CLI 整表 4 KiB 交互行上限导致的写入失败（改为按凭据/分块条目存储或安全文件句柄传递而非超长单行参数，杜绝多 OAuth 凭据写入硬失败！）。
4. **`CFG-04`/`05` [P1]：淘汰心跳线程目录锁 + `CacheWarmer` 止损**：
   - 将配置/凭据/信任锁迁移至基于标准库 `File::try_lock()`（或 `kiana_core::file_lock`）的内核文件锁（无 OS 心跳线程、无 Windows `ENOTEMPTY` 崩溃死锁！）；
   - 修复 `src/cache/warmer.rs`：`refresh_run()` 遇 `Err(_)`、`StopReason::Error` 或 `cache_read == 0 || cache_write > 0` 时立即 `stop()` 杜绝烧钱死循环，加入累计 `spent_cost` 上限与保守输出先验（同时核对 `CacheWarmingMode` 默认值安全收敛）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-config -- --check
cargo check -p kiana-config --all-targets
cargo clippy -p kiana-config --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-config --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S4_result.md`。
