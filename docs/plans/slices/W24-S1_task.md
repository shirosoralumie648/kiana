# Slice `W24-S1`: `kiana-headless-protocol` Stage 2B 全量闭环（版本化 JSON Schema/TS 导出、语义化 CI 退出码 `0/2/3/4/5/130`、事件对齐与 `--json-schema` 顶层数组 · `PM-01/02/03/08/09/10/11`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-headless-protocol/**` 与结果报告 `docs/plans/slices/W24-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-headless-protocol.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.4 & §15.4 `kiana-headless-protocol` 行。

## 2. 核心整改清单（`PM-01/02/03/08/09/10/11` 全清，实现 `kiana-headless-protocol` 11/11 全量闭环）
1. **`PM-01` [Must-Have] 版本化 JSON Schema 与 TypeScript 类型导出 API**：
   - 提供确定性导出接口：`export_versioned_schema()`（携带 `schema_version` / 协议版本元数据）与纯字符串生成的 TypeScript 类型声明 `export_typescript_types()`，便于 `kiana schema export` 与多语言 SDK 直接消费，配快照回归测试。
2. **`PM-02` [Must-Have] 对齐 `StreamEvent` 缺失事件与 `initialize` / 取消帧**：
   - 核对并补齐控制流协议中缺失的握手、取消确认及高频流事件变体（保持向后兼容，不破坏既有 JSON 线格式反序列化）。
3. **`PM-03` [Must-Have] `ResultObject` 结构化错误原因/耗时 + 语义化 CI 退出码（`0/2/3/4/5/130`）**：
   - 定义权威语义化退出码常量与映射函数 `CiExitCode`：
     - `0`: 成功（`Success`）
     - `2`: 参数/配置/输入协议错误（`UsageOrConfigError`）
     - `3`: 鉴权/凭证失败（`AuthError`）
     - `4`: 权限/策略/沙箱拦截（`PermissionDenied`）
     - `5`: 预算/轮次/超时/限流耗尽（`BudgetOrTimeoutExceeded`）
     - `130`: 用户/信号中断（`Interrupted`）
   - 为 `ResultObject` 补齐可选结构化 `error_code`、`error_category`、`exit_code` 与 `duration_ms` 字段（`#[serde(default, skip_serializing_if = "Option::is_none")]` 保证 100% 向后兼容）。
4. **`PM-08/09/10/11` [Should/Nice-to-Have] `--json-schema` 顶层数组与协议健壮性**：
   - 放开 `--json-schema` 输出校验允许顶层数组（`type: "array"`）而不仅限于顶层 `object`；
   - 完善协议版本协商诊断、脱敏边界与黄金快照回归测试。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-headless-protocol -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-headless-protocol --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-headless-protocol --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
