# Slice `U2-S4-wire`: 将 `U2-S2`（Monaco 分屏/LSP/Problems/Structure）与 `U2-S3`（Search Everywhere/查找替换/真 Hunk/Blame/验收/Context X-Ray/双键位）正式挂载进实时 Desktop Workbench

## 上位依据
- [docs/plans/slices/U2-S2_result.md](U2-S2_result.md)
- [docs/plans/slices/U2-S3_result.md](U2-S3_result.md)
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §2–§4、§9（`UI-04`、`UI-05`、`UI-07`）

## 精确可写路径（严格边界）
- `desktop/ui/src/ide/{WorkbenchShell.tsx,LiveWorkbench.tsx,liveWorkspace.tsx}`（及相关 `desktop/ui/src/ide/**` 挂载胶水文件）
- `desktop/ui/src/state/**`（仅接线所需的桥接，不破坏既有单测）
- `desktop/ui/src/i18n/{en,zh-CN}.json`（务必同步成对新增，保持 `check_i18n_catalog.py` 始终通过）
- `desktop/ui/tests/**`
- `docs/plans/slices/U2-S4-wire_result.md`

**严禁修改**：任意 Rust 文件、`desktop/src-tauri/**`、根 `Cargo.toml`/`Cargo.lock`、`reference_project/**`；严禁执行 git 写命令。

## 核心交付要求
1. **挂载 `U2-S2` 编辑器与语义面板到真实工作台**：
   - 将 `LiveWorkbench.tsx` / `liveWorkspace.tsx` 中的旧单文件预览编辑器切换为 `U2-S2` 的 `SplitContainer` + `editorStore`（支持每 Space 多标签/Pin/横纵分屏/ETag 并发冲突条/Agent Gutter 足迹/选中代码 `Cmd+L`/`Cmd+I` 回传会话）；
   - 接入 `lspBridge.ts` 驱动 `StructurePanel`（`Alt+7`）与 `ProblemsVerifyPanel`（`Alt+6` + 一键“交给 Kiana 修复”）；
   - 将实时 `/events` 的 `workspace.fs_changed` 与 `cockpit.file_touch` 转发进 `editorStore`。
2. **挂载 `U2-S3` 搜索、Git 审查、四层验收、Context X-Ray 与双键位**：
   - 将旧搜索组件切换为 `U2-S3` 的 `SearchEverywhere`（绑定 `keymapStore` 的 300ms 双击 `Shift`）与 `WorkspaceSearch`（`Cmd/Ctrl+Shift+F/R`）；
   - 将底部 Local Changes & Diff 面板切换为 `U2-S3` 的 `ChangesDiffPanel`（直连 `/git/hunk`、`/git/undo`、`/git/blame`、`/git/commit` Secret Shield 与批量行内批注回传）；
   - 为 `ContextXRayPanel` 传入真实 `spaceId`、活跃 `cockpit.context_xray`（含 7 层 System Prompt）及 `pin`/`exclude-memory` 回调；为 `FourLayerAcceptance` 透传完整验收证据（严守 `Submitted ≠ Accepted`）；
   - 将 `keymapStore`（JetBrains 默认 / VS Code 热切换 + 三套布局预设 `Cmd+Shift+1/2/3`）接入顶栏切换器与全局键盘分发。
3. **全量构建、测试与品牌/隔离验收**：
   - 清理 `desktop/ui/dist` 并跑全量 `(cd desktop/ui && npm run build && npm test && npm run check:branding)`；
   - 跑通 `scripts/check_desktop_isolation.py` 与 `scripts/check_i18n_catalog.py`；
   - 补齐至少 1 条集成/组件测试验证 `LiveWorkbench` 真实挂载了 `SplitContainer`、`SearchEverywhere`、`ChangesDiffPanel`、`ContextXRayPanel` 与 `keymapStore`。

## 验收命令与证据输出
1. `(cd desktop/ui && npm run build && npm test && npm run check:branding)` 退出 0；
2. `python3 scripts/check_desktop_isolation.py && python3 scripts/check_i18n_catalog.py` 退出 0；
3. 将挂载清单与实测输出写入 `docs/plans/slices/U2-S4-wire_result.md`。
