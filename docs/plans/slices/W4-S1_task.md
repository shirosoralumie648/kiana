# W4-S1 任务书：`kiana-telemetry` 修正 4096 FIFO 过时注释 + 落地 CLOUD-W5.5 四管道隐私分级与 PII 脱敏引擎

## 目标
本切片独占 `crates/kiana-telemetry`（零新增 Cargo 依赖！），完成两件事：
1. **修正代码-注释矛盾（Phase 0 文档真源对齐）**：
   - 源码 `crates/kiana-telemetry/src/memory.rs:311-313` 已对 `CONTEXT_CARRIERS` 实施上限 4096 的 FIFO 淘汰（并有 `context_registry_evicts_oldest_carriers` 测试）；
   - 将 `crates/kiana-telemetry/src/memory.rs:77`、`memory.rs:262` 与 `crates/kiana-telemetry/src/lib.rs:75` 中宣称“没有淘汰 / 只增不减”的过时注释更新为准确说明“上限 4096、超出时 FIFO 淘汰最早条目”；
2. **落地 CLOUD-W5.5 四管道遥测隐私分级与服务端/客户端统一脱敏器（`crates/kiana-telemetry/src/privacy_pipelines.rs` ≤ 450 行）**：
   - 在 `crates/kiana-telemetry/src/lib.rs` 导出 `pub mod privacy_pipelines;`；
   - 定义：
     - `PrivacyTier::{Off, Essential, Diagnostics, Full}`（`#[default] Essential`）与 `TelemetryPipeline::{ProductMetrics, CrashDiagnostics, UsageBilling, AgentAudit}`；
     - `is_pipeline_enabled(tier, pipeline) -> bool`（`Off` 全关；`Essential` 仅开 `CrashDiagnostics` + `UsageBilling` 脱敏汇总；`Diagnostics` 增开 `ProductMetrics`；`Full` 含脱敏 `AgentAudit`）；
     - `TelemetryRecord` 与 `PrivacyRedactor::prepare_for_export(tier, record, is_ephemeral_guest) -> Option<SanitizedRecord>`：
       - `is_ephemeral_guest == true` 时强制阻断所有非匿名遥测上报（`Off` 语义，零访客关联信息留存！）；
       - `Essential` 档位下强制白名单裁剪字段（仅保留错误码/版本/平台/token 计数汇总，绝不发送 prompt/源码/工具参数）；
       - 全档位对 Bearer token、`sk-`/`ghp_`/`AKIA` 等 API key、以及 Unix/Windows 本地绝对路径（`/home/...`、`/Users/...`、`C:\Users\...`）执行确定性正则/字面脱敏（替换为 `[REDACTED]` / `<local-path>`）；
       - 导出 JSON 严格走 `kiana_json::js_object::stringify`（零 `serde_json::to_string`！）；
   - 新建集成测试 `crates/kiana-telemetry/tests/privacy_pipelines.rs` 覆盖 4×4 档位管道矩阵、默认 `Essential` 白名单裁剪、访客模式强制拒绝、多类密钥/路径脱敏与 `kiana_json` 规范编码。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-telemetry/src/lib.rs`
- EDIT `crates/kiana-telemetry/src/memory.rs`
- NEW `crates/kiana-telemetry/src/privacy_pipelines.rs`
- NEW `crates/kiana-telemetry/tests/privacy_pipelines.rs`
- NEW `docs/plans/slices/W4-S1_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **保留工作树已有本地改动**：改动前先检查 `git diff -- crates/kiana-telemetry/src/memory.rs`，100% 保留已有改动！严禁触碰 `otel/`、`Cargo.toml`、`Cargo.lock`！
3. **保持 0 原生 OS 依赖（WASM 严格门禁）**：`kiana-telemetry` 是 `check_wasm_portability.py` 硬门禁 crate，严禁新增任何依赖或平台特定 API！
4. **平衡档红线与 JSON 约束**：新生产文件 ≤ 600 行、新函数 ≤ 120 行、零 `serde_json::to_string`。
5. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
6. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W4-S1_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-telemetry/src/privacy_pipelines.rs
rg -n "serde_json::to_string" crates/kiana-telemetry/src/ || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-telemetry
cargo check -p kiana-telemetry --all-targets
cargo clippy -p kiana-telemetry --no-deps -- -D warnings || cargo clippy -p kiana-telemetry --no-deps
cargo nextest run -p kiana-telemetry --test privacy_pipelines --lib --test-threads 4
git status --short -- crates/kiana-telemetry/
```

完成后将中文结果报告写入 `docs/plans/slices/W4-S1_result.md`。
