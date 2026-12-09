# Slice `W20-S16b`: `kiana-env-client` PRD Stage 0 Quick-Win 清零（`PM-05/06/07`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-env-client/**` 与结果报告 `docs/plans/slices/W20-S16b_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-env-client.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-env-client` 行。

## 2. 核心整改清单（`PM-05/06/07`）
1. **`PM-05` [Quick-Win] 修复 Linux 连接超时/鉴权失败盲目回退 PowerShell 探测导致耗时翻倍至 120s**：
   - 当首次 POSIX/SSH 探测因连接超时、认证失败、Host Key 拒绝或主机不可达失败时，立即中止并反馈真实失败原因，**绝不再盲目重试 PowerShell 探测**（仅在明确确认对端是 Windows SSH 环境或 POSIX shell 缺失但认证已成功时才切 Windows 路径）。
2. **`PM-06` [Quick-Win] 清除 Node.js 机器码报错文案，升级为三段式人话诊断**：
   - 替换 `spawn ssh ENOENT`、`timeout:undefined`、`code null` 等 Node.js 移植报错，输出清晰的原因、主机/命令上下文及下一步可复制排查命令（并确保不回显凭据/令牌）。
3. **`PM-07` [Quick-Win] 为首次探测与远端 Daemon 上传增加阶段/字节进度回调与取消支持**：
   - 为探测与 Daemon 上传链路提供结构化进度回调/事件（含阶段名称、已传字节数、总字节数）并响应 `CancellationToken` / 中断信号及时中止传输与子进程，补齐进度与取消单元测试。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-env-client -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-env-client --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-env-client --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
