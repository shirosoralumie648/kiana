# Slice `U2-S1`: 共享 `kiana-lsp` WS 桥接、`rg` 搜索替换、真实 Hunk/Undo/Blame/Commit 与 `FileTouch`/`ContextXRay` 投影

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §6.2、§7、§12.2–§12.3、§13.1
- [protocol/ide-local-v1.schema.json](../../../protocol/ide-local-v1.schema.json)
- 前置已完成：`U1-S1`（`kiana-host --protocol http` 基础 IDE/FS/Git/PTY 路由）。

## 精确可写路径（严格边界）
- `crates/kiana-host/src/ide/**`
- `crates/kiana-rpc-print/src/daemon/**`
- `crates/kiana-session/src/cockpit_projection.rs`（新增只增不破投影模块，及 `crates/kiana-session/src/lib.rs` 导出）
- `docs/plans/slices/U2-S1_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`crates/kiana-lsp/**`（仅复用其既有公开接口！）、`.config/arch-ratchet.json`、`desktop/ui/**`；严禁执行 git 写命令。

## 核心交付要求
1. **共享 `kiana-lsp` WebSocket JSON-RPC 桥（零重复起第二个 Language Server）**：
   - 在 `crates/kiana-host/src/ide/lsp_bridge.rs` 落地 `WS /api/v1/spaces/:id/lsp`（与单次请求辅助路径）：按文件 URI / `language_id` 路由到共享 `LspManager` 进程池；
   - 完整透传 `textDocument/{didOpen,didChange,didSave,didClose,completion,hover,definition,typeDefinition,implementation,references,documentSymbol,prepareRename,rename,codeAction}`、`workspace/symbol` 以及服务端主动推送 `textDocument/publishDiagnostics`；
   - 协调编辑器的 `didOpen/didChange` 与 Agent 磁盘修改的版本号单调递增，防止覆盖未保存脏缓冲；对 `WorkspaceEdit` 强制做 Space 根目录边界校验（越界拒绝 `403 E_PATH_OUTSIDE_WORKSPACE`）。
2. **`rg` 全仓搜索与原子多文件替换（带 `undo_token`）**：
   - `GET /api/v1/spaces/:id/search?q=&regex=&case=&glob=&limit=500`：优先调用 `rg --json`（不可用时安全回退内置目录遍历），尊重 `.gitignore` 与 Space 边界；
   - `POST /api/v1/spaces/:id/replace`：支持 `dry_run` 预览与基于 `expected_etags` 的原子替换，生成内存/磁盘可逆快照并返回 `undo_token`（配 `POST /api/v1/spaces/:id/replace/undo`）。
3. **真实工作区 Git Hunk 留/拒 + 10 步 Undo 栈 + Blame + Secret Shield Commit**：
   - `POST /api/v1/spaces/:id/git/hunk`（`accept|revert|stage|unstage`）：真实对工作区/暂存区应用或撤销指定 Hunk（绝非假状态），记录最多 10 步快照并返回 `undo_id`；
   - `POST /api/v1/spaces/:id/git/undo`：按 `undo_id` 恢复上一步 Hunk/文件状态；
   - `GET /api/v1/spaces/:id/git/blame?path=...`：返回按行范围分组的真实 `git blame --porcelain` 数据；
   - `POST /api/v1/spaces/:id/git/commit`：提交前强制跑 Secret Shield 扫描（复用/调用既有密钥检测模式），检出密钥时拦截返回 `422 E_SECRET_DETECTED` + 命中路径与行号，绝不把密钥写进提交。
4. **`FileTouchIndex` 与 `ContextXRay` 后端投影（`cockpit_projection.rs`）**：
   - 维护每 Space/Work/Run 的 `FileTouchIndex`（记录 `read` / `modified` / `conflict` / `verified` 及行范围、`worker`、`step_label`、`decision_id`），通过 `/events` 实时推送 `cockpit.file_touch`；
   - 推送 `cockpit.context_xray`（含 `rules`/`plan`/`memory`/`files`/`history` 分桶 Token 明细、`cache_hit_ratio`、以及 7 层 System Prompt 分段摘要 `CACHED_PREFIX` vs `DYNAMIC_SUFFIX`）；
   - 提供 `POST /api/v1/spaces/:id/context/pin` 与 `POST /api/v1/spaces/:id/context/exclude-memory` 供前端一键 Pin 文件或排除过期记忆并在下一轮编译生效。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo clippy -p kiana-host -p kiana-rpc-print -p kiana-session --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 cargo nextest run -p kiana-host -p kiana-rpc-print -p kiana-session` 全绿（含共享 LSP 复用测试、ETag 409、真实 Git Hunk 落盘+撤销、Secret Shield 422 拦截、路径越界 403、`FileTouch`/`ContextXRay` 事件推送测试）；
3. `python3 scripts/check_architecture.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
4. 完整验证记录写入 `docs/plans/slices/U2-S1_result.md`。
