# Slice `W20-S10`: `kiana-telemetry` PRD Stage 0 环境变量真值表/脱敏与报错修复（`PM-04/05/06`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-telemetry/**` 与结果报告 `docs/plans/slices/W20-S10_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续保持 WASM 严格可移植（`check_wasm_portability.py` 0 blockers）**！
- **权威参考**：阅读 `reports/crate-pm-audit/kiana-telemetry.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.4 & §15.4 `kiana-telemetry` 行。

## 2. 核心整改清单（`PM-04/05/06` 全清）
1. **`PM-04` [Quick-Win] OTLP 配置与导出报错三段式人话化**：
   - OTLP 配置解析报错明确告知非法值（脱敏处理）、配置来源（环境变量/配置键）及全部合法枚举值；
   - HTTP/gRPC 导出失败保留截断脱敏后的服务端错误正文与常见排障提示（如 401 检查鉴权头、404 检查 `/v1/traces` 路径）。
2. **`PM-05` [Quick-Win] 统一环境变量布尔真值表**：
   - 彻底消除 `KIANA_TELEMETRY=false` 拦不住 OTLP、`KIANA_OFFLINE=0` 反成离线、`CAPTURE=1` 静默无效等矛盾：建立统一、大小写不敏感的真值解析函数（真：`1`/`true`/`yes`/`on`；假：`0`/`false`/`no`/`off`/空串）并贯穿 `kiana-telemetry` 全部环境变量入口。
3. **`PM-06` [Quick-Win] 修复路径脱敏正则吞斜杠命令与 `last_export_error` 恢复不清零**：
   - 收紧本地路径脱敏正则，精准脱敏真实绝对路径（`/Users/...`、`/home/...`、`C:\Users\...` 等），**绝不误吞** `/help`、`/compact`、`/plan` 等斜杠命令或整句报错文本；
   - 在一次成功 OTLP 导出后自动清除 `last_export_error`，避免网络恢复后仍持续误告警。

## 3. 测试与验收（全部必须通过）
- 补充全面单测覆盖统一布尔真值表（`KIANA_TELEMETRY=false`/`KIANA_OFFLINE=0`）、OTLP 配置枚举报错、斜杠命令不被路径脱敏误吞、`last_export_error` 成功后自动清零。
- 必须执行并记录退出码（若沙箱拒绝回环 TCP，标明受限用例并过滤复跑其余全部用例，主控将在宿主机实网复跑！）：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-telemetry -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-telemetry --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-telemetry --test-threads 4
  python3 scripts/check_wasm_portability.py --strict-all
  python3 scripts/check_architecture.py --check-ratchet --check-serde
  ```
- 将中文结果报告写入 `docs/plans/slices/W20-S10_result.md`。
