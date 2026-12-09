# W2-S2 任务书：`kiana-config` 纯结构拆解 `settings/mod.rs`（6,821 行）+ 遥测隐私档位与双层配置分类

## 目标
本切片独占 `crates/kiana-config/src/settings/mod.rs`（及其新拆出的子模块）与新增产品化配置模块，完成两件事：
1. **纯结构拆解 `crates/kiana-config/src/settings/mod.rs`（6,821 行，当前工作树无未提交修改）**：
   - 将 `settings/mod.rs` 中的大块类型定义、读写/合并逻辑、schema/字段校验、热重载/watch、内联测试（若有）拆分为职责清晰的兄弟子模块（如 `settings/types.rs`、`settings/schema_fields.rs`、`settings/manager.rs`、`settings/merge.rs`、`settings/watch.rs`、`settings/permissions_model.rs`、`settings/tests.rs` 等），使 `settings/mod.rs` 及每个新生产子模块 ≤ 600 行（且不改变任何已有公开路径 `kiana_config::settings::*` 与行为）；
   - **绝对不触碰** `settings/{env,managed_files,strict}.rs` 等当前已有本地修改的兄弟文件！
2. **落地 CLOUD-W5.5 / W6 配置分类与四管道遥测隐私档位（新增独立模块 `crates/kiana-config/src/cloud_sync.rs` + 单测）**：
   - 新增 ≤ 400 行独立模块 `crates/kiana-config/src/cloud_sync.rs`（在 `crates/kiana-config/src/lib.rs` 导出 `pub mod cloud_sync;`），定义：
     - `TelemetryPrivacyTier`：`Off` | `Essential`（`#[default]`）| `Diagnostics` | `Full`，以及 4 条独立遥测管道枚举 `TelemetryPipeline::{ProductMetrics, CrashDiagnostics, UsageBilling, AgentAudit}` 与确定性准入函数 `is_pipeline_enabled(tier, pipeline) -> bool`（`Off` 全关；`Essential` 仅开 `CrashDiagnostics` + `UsageBilling` 脱敏汇总；`Diagnostics` 增开 `ProductMetrics`；`Full` 含脱敏 `AgentAudit`）；
     - 双层配置分类 `ConfigLayer::{PortableProfile, MachineLocal}` 与确定性字段归属函数 `classify_setting_key(key: &str) -> ConfigLayer`（如模型偏好、主题、快捷键、通用 prompt 归 `PortableProfile`；绝对路径、sandbox roots、SSH/代理/本机证书/工具二进制路径、项目信任白名单归 `MachineLocal`，永不跨设备同步！）；
     - `SharingScope::{PrivateDevice, AccountSync, TeamShared, EphemeralOnly}` 与 `DeviceSyncConfig`（默认 fail-closed、支持 `kiana_json` 规范序列化）；
   - 新建独立集成测试 `crates/kiana-config/tests/cloud_sync_config.rs` 覆盖全部 4 档位×4 管道矩阵、双层配置分类边界（防本机路径/信任泄露到可同步配置）与 `kiana_json` 往返序列化。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-config/src/lib.rs`（仅新增 `pub mod cloud_sync;`）
- EDIT `crates/kiana-config/src/settings/mod.rs` + NEW 拆出的 `crates/kiana-config/src/settings/<new_submod>.rs`（严禁覆盖任何已有同名文件！）
- NEW `crates/kiana-config/src/cloud_sync.rs`
- NEW `crates/kiana-config/tests/cloud_sync_config.rs`
- NEW `docs/plans/slices/W2-S2_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`、`git mv`。
2. **严禁触碰已有本地改动的文件**：`settings/{env,managed_files,strict}.rs`、`auth/keyring/{auto,macos_security}.rs`、`tests/auth_storage_keyring.rs`、`tests/support/keyring.rs`、`Cargo.toml`、`Cargo.lock` 一律不得修改！
3. **禁止使用 `serde_json::to_string`**（严格遵守 `clippy.toml` 与 `CLAUDE.md` 硬约束 #3，JSON 序列化统一走 `kiana_json`）。
4. **平衡档体积红线**：所有新建文件必须满足 `prod_lines <= 600`、`max_fn_lines <= 120`、`inline_test_lines <= 150`；原 `settings/mod.rs` 拆解为纯结构移动，零逻辑改动、零公开 API 破坏。
5. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
6. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W2-S2_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-config/src/settings/*.rs crates/kiana-config/src/cloud_sync.rs
cargo fmt --check -p kiana-config
cargo check -p kiana-config --all-targets
cargo clippy -p kiana-config --no-deps -- -D warnings || cargo clippy -p kiana-config --no-deps
cargo nextest run -p kiana-config --test cloud_sync_config --test-threads 4
cargo nextest run -p kiana-config --lib --test-threads 4
git status --short -- crates/kiana-config/
```

完成后将中文结果报告写入 `docs/plans/slices/W2-S2_result.md`。
