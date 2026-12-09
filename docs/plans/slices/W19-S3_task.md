# Slice `W19-S3`: `desktop/src-tauri/` & `desktop/ui/` 接线 `kiana-desktop-core` Ed25519 更新验签与 Cloud Sync 状态

## 1. 严格边界与禁令
- **唯一可修改路径**：`desktop/src-tauri/**`、`desktop/ui/**` 与结果报告 `docs/plans/slices/W19-S3_result.md`。
- **绝对禁止修改**：根目录 `Cargo.toml`、`Cargo.lock`、`desktop/src-tauri/Cargo.toml`、`desktop/src-tauri/Cargo.lock` 或 `crates/**` 下任何文件；禁止任何 `git` 写操作；禁止在 Rust 生产/wire 路径使用 `serde_json::to_string` 等（统一用 `kiana-json`）；严禁破坏 `scripts/check_desktop_isolation.py` 隔离契约（`desktop/src-tauri` 仅依赖 `kiana-desktop-core`/`kiana-session-core`/`kiana-json`）。
- **前置依赖**：`kiana-desktop-core`（`W16-S6`，已完成 `DC-01` Ed25519 `Ed25519SignatureVerifier` + `DC-02` 路径/sidecar 安全 + `W11-S3` `sync_status`）与 `kiana-host`（`W19-S2`）均已完成；可阅读 `crates/kiana-desktop-core/src/update_policy.rs`、`crates/kiana-desktop-core/src/sync_status.rs`、`desktop/src-tauri/src/{commands.rs,live_backend.rs,security.rs}`。

## 2. 核心整改清单
1. **接入 `kiana-desktop-core` Ed25519 更新验签 (`DC-01`)**：
   - 在 `desktop/src-tauri/src/commands.rs` / `security.rs` 中将更新包校验路径全面切换至 `kiana-desktop-core` 提供的 `Ed25519SignatureVerifier` + `UpdateVerifier`（严禁放行未验签或仅靠占位校验的更新元数据/产物！），并在 Tauri 命令面暴露受验证的更新校验状态与明确错误反馈。
2. **接入 `kiana-desktop-core::sync_status` 云同步与设备状态投影 (`W11-S3`)**：
   - 在 `desktop/src-tauri/src/commands.rs` / `live_backend.rs` 中接线 `kiana_desktop_core::sync_status`（同步健康度、本地/远端状态汇总、最近错误脱敏与离线队列信息），暴露只读查询命令（例如 `get_sync_status` / 融入现有 desktop shell state payload）供 `desktop/ui/` 安全消费。
   - 在 `desktop/src-tauri/src/live_backend.rs` 配合 `W19-S2` `kiana-host` 的 `workspace_trusted` 状态（若有变动，保持 `shell_contract.rs` 契约同步更新），确保未受信任工作区状态能透传给桌面端 UI 提示而非静默 fail-open。
3. **前端 `desktop/ui/` 最小干净对接与全量回归**：
   - 在 `desktop/ui/` 类型定义/桥接层（如 `src/lib/` 或 IPC adapter）对齐新增的 `sync_status` 与 `update_policy` 验签状态契约，保证 TypeScript 严格类型检查与现有 50+ Vitest 用例 + Vite build 全部通过！

## 3. 测试与验收（全部必须通过）
- 补充 `desktop/src-tauri` 集成测试（更新验签合法签名放行/伪造签名拒绝、`sync_status` 状态投影正确且敏感信息已脱敏）及 `desktop/ui` 对应单测。
- 必须执行并记录全部退出码：
  ```bash
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt --manifest-path desktop/src-tauri/Cargo.toml -- --check
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy --manifest-path desktop/src-tauri/Cargo.toml --all-targets -- -D warnings
  CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo test --manifest-path desktop/src-tauri/Cargo.toml
  python3 scripts/check_desktop_isolation.py
  cd desktop/ui && npm test && npm run build
  ```
- 将完整中文结果报告写入 `docs/plans/slices/W19-S3_result.md`。
