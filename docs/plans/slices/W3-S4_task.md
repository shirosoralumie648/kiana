# W3-S4 任务书：`kiana-desktop-core` 落地桌面端 Mesh 远控桥接、本地策略天花板与临时会话零落盘守卫

## 目标
本切片独占 `crates/kiana-desktop-core`（零新增 Cargo 依赖！），为桌面端 Tauri 2 + `kiana-host` sidecar 补齐 CLOUD-W5.5 / W6 核心控制面逻辑：
1. 新增 `crates/kiana-desktop-core/src/mesh_bridge.rs`（≤ 450 行，每个函数 ≤ 120 行，严禁 `serde_json::to_string`，统一用 `kiana_json`），实现：
   - **`DesktopMeshConfig`**：出站 WSS 控制面 URL（强制 `wss://` 或 `ws://127.0.0.1` 本地回环，拒绝明文远端 `ws://`）、心跳周期、重连退避与本地策略天花板 `DesktopLocalCeiling`（允许的根工作区目录列表、是否允许写/shell、最大并发远控任务数、E2EE 强制开关）；
   - **`evaluate_remote_dispatch(&DesktopLocalCeiling, &RemoteDispatchRequest)`**：本地设备强裁决门禁——任何越出允许工作区根目录（规范化拒绝 `..`）、请求关闭沙箱、超过并发上限或违反只读/E2EE 要求的远端派工，**在本地硬拒绝**并输出结构化 `CeilingDenialReason`；
   - **`DesktopStepUpQueue`**：管理来自临时登录访客的远控写操作 Step-up Approval 队列（单调过期、一次性消费防重放、并发双点仅首次生效）；
   - **`EphemeralDesktopGuard`**：当用户以 `--ephemeral` 临时模式打开桌面端/侧栏时，明确阻断 `desktop.json`、历史会话索引与凭据持久化写入（全部限制在内存态，退出即清理）；
2. 在 `crates/kiana-desktop-core/src/lib.rs` 导出 `pub mod mesh_bridge;`，并在 `crates/kiana-desktop-core/tests/mesh_bridge.rs` 编写全面的确定性集成测试（覆盖 URL 安全校验、本地策略天花板全边界拒止、Step-up 防重放与超时失效、Ephemeral 零落盘守卫与 `kiana-json` 规范输出）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-desktop-core/src/lib.rs`（仅新增 `pub mod mesh_bridge;`）
- NEW `crates/kiana-desktop-core/src/mesh_bridge.rs`
- NEW `crates/kiana-desktop-core/tests/mesh_bridge.rs`
- NEW `docs/plans/slices/W3-S4_result.md`

## 硬约束
1. **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
2. **依赖零变化**：严禁修改 `Cargo.toml` / `Cargo.lock`（检查 `crates/kiana-desktop-core/Cargo.toml` 现有依赖，仅使用既有依赖与标准库！）。
3. **严禁触碰 `crates/kiana-desktop-core/src/` 其余已有文件**（保留全部已有本地改动）。
4. **平衡档体积红线与 JSON 约束**：新生产文件 ≤ 600 行、新函数 ≤ 120 行、零 `serde_json::to_string`。
5. **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`。
6. **统一增量编译环境**（严禁跑 `--workspace`）：
   ```bash
   export CARGO_INCREMENTAL=1
   export RUSTC_WRAPPER=
   export CARGO_TARGET_DIR=/data/cargo-target
   export CARGO_BUILD_JOBS=4
   ```

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W3-S4_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

wc -l crates/kiana-desktop-core/src/mesh_bridge.rs
rg -n "serde_json::to_string" crates/kiana-desktop-core/src/ || echo "CLEAN: zero hits"
cargo fmt --check -p kiana-desktop-core
cargo check -p kiana-desktop-core --all-targets
cargo clippy -p kiana-desktop-core --no-deps -- -D warnings
cargo nextest run -p kiana-desktop-core --test-threads 4
git status --short -- crates/kiana-desktop-core/
```

完成后将中文结果报告写入 `docs/plans/slices/W3-S4_result.md`。
