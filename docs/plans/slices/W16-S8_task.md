# Slice W16-S8: `kiana-ext-api` — 清零 2 项安全/契约 P0 (`EXTAPI-001` 能力清单 + `EXTAPI-002` fail-closed 审批卡) + 结构化错误与事件结果扩展 (`EXTAPI-003/004`)

## 背景与范围
- 负责 crate：`crates/kiana-ext-api`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-ext-api.md`（重点 `EXTAPI-001/002/003/004`）。
- **建筑约束**：严禁破坏既有下游（`kiana-extensions`/`kiana-tools`/`kiana-interactive`/`kiana-builtin-extensions`）的公开签名编译兼容！新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`EXTAPI-001` [P0 · 声明式能力边界替代全有或全无信任]**：
   - 新增模块 `crates/kiana-ext-api/src/capabilities.rs`（≤ 240 行，导出自 `lib.rs`）：定义 `ExtensionCapabilities` / `ExtensionCapabilityManifest`（拆分 `shell_exec`、`fs_read_roots`、`fs_write_roots`、`allowed_hosts`、`provider_intercept`、`provider_register`、`mcp_register`、`terminal_raw_input`、`session_mutate`、`env_read`、`memory_max_pages`、`fuel`、`timeout_ms`，默认全关闭最小权限，项目级扩展严禁默认授予 `shell_exec`！），并提供 `check_capability(...) -> Result<(), ExtensionApiError>` 门控辅助；
   - 保持现有 `ExtensionApi` 方法向后兼容同时新增带能力校验的边界封装。
2. **`EXTAPI-002` [P0 · 修复 `ExtensionUiContext` 审批卡默认聚焦允许与静默吞卡]**：
   - 修复 `src/ui.rs` 中 `PermissionCardRequest::dangerous` 审批卡默认聚焦行为：危险操作强制默认聚焦 `Reject` / `Deny`（fail-closed！），补齐取消支持与 `UiPromptContext` 对 `plan_approval`/`ask_user`/`permission_card` 的完整转发覆盖测试，杜绝 TUI 包装层静默吞掉审批卡！
3. **`EXTAPI-003`/`004` [P1]：结构化 `ExtensionApiError` 与显式可变事件结果**：
   - 定义 `thiserror` 驱动的 `ExtensionApiError`（`StaleInstance`/`NotInitialized`/`InvalidSchema`/`DuplicateRegistration`/`CapabilityDenied`/`Serialization`）；
   - 为 `ToolCallEventResult` / `BeforeAgentStartEventResult` 增补可选显式补丁字段（如 `updated_input: Option<JsonObject>`，默认 `None` 保持完全向后兼容）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-ext-api -- --check
cargo check -p kiana-ext-api --all-targets
cargo clippy -p kiana-ext-api --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-ext-api --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S8_result.md`。
