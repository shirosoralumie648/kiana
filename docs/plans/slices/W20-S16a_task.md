# Slice `W20-S16a`: `kiana-core` PRD Stage 0 Quick-Win 清零（`PM-CORE-04/05/06` + 0 CPO 红线残影）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-core/**` 与结果报告 `docs/plans/slices/W20-S16a_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-core.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.4 `kiana-core` 行。

## 2. 核心整改清单（`PM-CORE-04/05/06` + 清零 `kiana-core` CPO 红线）
1. **`PM-CORE-04` [Quick-Win] 完善代理协议解析与错误归因并清除 `undici` UA 残影**：
   - 支持 `socks5h://` 等常见代理协议解析与清晰校验错误（指明出错的环境变量名与合法格式示例，脱敏代理 URL 中的账密）；彻底清除 `http_dispatcher.rs` 中的 `undici` / Node 残影 User-Agent 与错误文案，改为原生 `kiana/<version>` 标识。
2. **`PM-CORE-05` [Quick-Win] 统一 `KIANA_OFFLINE` 布尔真值解析与离线阻断人话提示**：
   - 将 `KIANA_OFFLINE` 解析统一到真值/假值集合（`1`/`true`/`yes`/`on` 为开启，`0`/`false`/`no`/`off`/空串为关闭，大小写不敏感），修复 `KIANA_OFFLINE=0` 或 `KIANA_OFFLINE=false` 被误判为离线模式的坑，并提供清晰的离线拦截提示与解除方式。
3. **`PM-CORE-06` [Quick-Win] 修复 `/release-notes` / `changelog.rs` 版本排序与残影**：
   - 修复语义化版本号排序（如 `0.10.0` 必须排在 `0.9.0` 之后而非字符串字典序颠倒，合理处理预发布标签），并清除 `changelog.rs` 中的 CPO 红线残影。
4. **清零 `crates/kiana-core/src/**` 全部 CPO 静态红线命中**：
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-core/` 剩余违规数为 **0**。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-core -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-core --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
