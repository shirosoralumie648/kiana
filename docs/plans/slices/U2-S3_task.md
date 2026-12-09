# Slice `U2-S3`: `Shift×2` Search Everywhere、全仓查找替换、真实 Hunk/Blame 审查、四层验收、Context X-Ray 与双键位引擎

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §2、§4、§9（`UI-04`、`UI-05`、`UI-07`）、§11.2、§13
- [docs/specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) §5.3（Context X-Ray 7 层 System Prompt 透视）
- 前置已完成：`U1-S3` 与 `U2-S1`。
- **并发约束**：本切片可与 `U2-S2` 并行开发，严禁写入 `U2-S2` 独占文件！

## 精确可写路径（严格边界）
- `desktop/ui/src/ide/search/**`
- `desktop/ui/src/ide/panels/ChangesDiffPanel.tsx`
- `desktop/ui/src/cockpit/FourLayerAcceptance.tsx`
- `desktop/ui/src/cockpit/ContextXRayPanel.tsx`
- `desktop/ui/src/state/keymapStore.ts`
- `desktop/ui/tests/unit/search_diff_keymap.test.ts`
- `docs/plans/slices/U2-S3_result.md`

**严禁修改**：`desktop/ui/src/ide/editor/**`、`desktop/ui/src/api/lspBridge.ts`、`desktop/ui/src/state/editorStore.ts`、`desktop/ui/src/ide/panels/{ProblemsVerifyPanel,StructurePanel}.tsx`、`desktop/ui/src/i18n/**`；严禁修改任意 Rust 文件；严禁执行 git 写命令。

## 核心交付要求
1. **`Shift×2` Search Everywhere（`desktop/ui/src/ide/search/SearchEverywhere.tsx`）**：
   - 精准识别 300ms 内双击 `Shift`（绝不误触大写字母输入或组合快捷键）；
   - 支持 6 标签：`All` / `Files` / `Symbols`（调用 `workspace/symbol`）/ `Works` / `Actions` / `Settings`；
   - 键盘上下导航、模糊高亮、最近访问置顶与直接跳转到文件行/动作/设置项。
2. **全仓 `rg` 查找与原子替换预览窗（`WorkspaceSearch.tsx`）**：
   - 绑定 `Cmd/Ctrl+Shift+F` 与 `Cmd/Ctrl+Shift+R`，支持正则、大小写、glob 过滤、按文件折叠结果与上下文预览；
   - 替换前先调用 `POST /api/v1/spaces/:id/replace { dry_run: true }` 展示精确变更预览，确认执行后保留 `undo_token` 并在 Toast 提供一键「撤销全部替换」。
3. **JetBrains 级 Local Changes、真实 Hunk 留/拒与 Git Blame（`ChangesDiffPanel.tsx`）**：
   - 按 Work / Changelist 逻辑分组展示变更文件，统计增删行数与验收标记；
   - 集成 `@pierre/diffs`（Unified / Split 双视图），每个 Hunk 按钮直连 `POST /api/v1/spaces/:id/git/hunk`（Accept / Revert / Stage），成功后弹出带 `undo_id` 的 10 秒 Toast Undo（直连 `/git/undo`）；
   - 支持在 Diff 任意行添加多条行内批注，一键「将 N 条批注打包回传 Agent 返工」（调用 `steer` / `prompt` 携带精确 `diff_hunk` 锚点）；
   - 集成文件级 Git Blame 视图与带 Secret Shield 拦截提示的本地 Commit 抽屉（遇到 `422 E_SECRET_DETECTED` 高亮命中位置）。
4. **四层验收面板（`FourLayerAcceptance.tsx`）与 Context X-Ray（`ContextXRayPanel.tsx`）**：
   - 四层验收严格区分 `Build / Unit Test / Independent Verify / Acceptance`，**严守 `Submitted ≠ Accepted` 红线**（未通过独立验证绝不渲染“已验收/绿灯”，遇 `SpecTestConflict` 醒目展示双边证据）；
   - Context X-Ray 实时展示分桶 Token 占比条（`rules`/`plan`/`memory`/`files`/`history`）、KV-Cache 命中率以及 **7 层 System Prompt 结构透视（`CACHED_PREFIX` vs `DYNAMIC_SUFFIX`）**，支持点击排除过期记忆（`POST .../context/exclude-memory`）、Pin/Unpin 文件（`POST .../context/pin`）、一键触发 `/compact` 或 `/handoff`。
5. **JetBrains（默认）+ VS Code 双键位映射引擎与三套布局预设（`keymapStore.ts`）**：
   - 支持 `jetbrains`（默认：`Shift×2` Search Everywhere、`F12`/`Cmd+B` 跳定义、`Shift+F6` 重命名、`Alt+Enter` Quick Fix、`Alt+1/4/6/7/9` 工具窗）与 `vscode`（`Cmd+P`、`Cmd+Shift+P`、`F2` 重命名）热切换；
   - 支持 `Cmd+Shift+1`（Agent Focus）/ `Cmd+Shift+2`（IDE Split）/ `Cmd+Shift+3`（Review & Diff）三套布局预设切换并持久化。

## 验收命令与证据输出
1. `(cd desktop/ui && npm run build && npm test)` 退出 0；
2. `desktop/ui/tests/unit/search_diff_keymap.test.ts` 覆盖：双击 Shift 检测边界条件、双键位解析切换、四层验收红线断言（测试失败/未验收时零 `Accepted` 渲染）、Context X-Ray 分桶占比与记忆排除状态更新、Hunk Undo 交互；
3. `python3 scripts/check_desktop_isolation.py` 退出 0；
4. 完整验证记录写入 `docs/plans/slices/U2-S3_result.md`。
