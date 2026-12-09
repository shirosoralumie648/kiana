# Slice `W21-S13a`: `kiana-host` PRD Stage 0 Quick-Win 与 CPO 红线归零（`HOST-PM-07/08/09` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-host/**` 与结果报告 `docs/plans/slices/W21-S13a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `x86_64-pc-windows-msvc` 交叉编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-host.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2 & §15.4 `kiana-host` 行。

## 2. 核心整改清单（`HOST-PM-07/08/09` + 清零 `kiana-host` 全部 9 处 CPO 静态红线）
1. **`HOST-PM-07` [Quick-Win] 安全输出配对凭证与修正默认 `--cwd`**：
   - 修复未显式设置 `KIANA_HOST_TOKEN` 时静默生成盲令牌导致客户端无法连接的问题（通过受控安全通道/一次性配对文件或清晰指引输出配对方式，且不泄露到公共日志）；修正默认 `--cwd` 使用调用方当前工作目录而非落到内部会话目录。
2. **`HOST-PM-08` [Quick-Win] `--help`/`--version` 输出到 stdout + 支持 `--flag=value` + 清晰 CLI 报错**：
   - 将 `--help`/`--version` 正常输出至 `stdout`（退出码 `0`）；全面支持 `--flag=value` 参数格式与清晰参数解析报错。
3. **`HOST-PM-09` [Quick-Win] 结构化带时间戳/级别/PID 日志且不毁坏 `$HOME` 排障路径**：
   - 日志记录包含时间戳、日志级别与 PID，保留可读本地目录结构（用 `~` 缩写 `$HOME` 而非粗暴替换为 `[redacted]` 毁坏排障路径）并避免静默丢日志。
4. **清零 `crates/kiana-host/src/**` 全部 9 处 CPO 静态红线命中**：
   - 清除 `cli.rs`（4 处 `wp21`/`WP21`）与 `lifecycle.rs:140`（1 处 `WP21`）中的内部里程碑代号；
   - 治理 `lib.rs`（4 处 `eprintln!`）改为受控 stderr 写入器或结构化错误返回；
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-host/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-host -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-host --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-host --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-host --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
