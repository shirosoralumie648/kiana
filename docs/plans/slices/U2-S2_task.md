# Slice `U2-S2`: Monaco Editor 多标签分屏、共享 `kiana-lsp` 语义能力、ETag 并发冲突状态机与 Agent Gutter 足迹

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §4、§9（`UI-04`、`UI-05`）、§11.2、§13.1–§13.2
- 前置已完成：`U1-S3`（`KianaDaemonClient` 实连闭环）与 `U2-S1`（后端共享 LSP 桥与 `FileTouchIndex`）。
- **并发约束**：本切片可与 `U2-S3` 并行开发，严禁写入 `U2-S3` 独占文件！

## 精确可写路径（严格边界）
- `desktop/ui/src/ide/editor/**`
- `desktop/ui/src/api/lspBridge.ts`
- `desktop/ui/src/state/editorStore.ts`
- `desktop/ui/src/ide/panels/ProblemsVerifyPanel.tsx`
- `desktop/ui/src/ide/panels/StructurePanel.tsx`
- `desktop/ui/tests/unit/editor_lsp.test.ts`
- `docs/plans/slices/U2-S2_result.md`

**严禁修改**：`desktop/ui/src/ide/search/**`、`desktop/ui/src/ide/panels/ChangesDiffPanel.tsx`、`desktop/ui/src/cockpit/{FourLayerAcceptance,ContextXRayPanel}.tsx`、`desktop/ui/src/state/keymapStore.ts`、`desktop/ui/src/i18n/**`（如需新增 i18n key 请先复用现有或由汇总集成补齐，避免与 `U2-S3` 写冲突）；严禁修改任意 Rust 文件；严禁执行 git 写命令。

## 核心交付要求
1. **Monaco Editor 多标签与横纵分屏引擎（`editorStore.ts` + `ide/editor/MonacoHost.tsx` + `TabBar.tsx` + `SplitContainer.tsx`）**：
   - 支持多标签、Pin 固定、中键/快捷键关闭、拖拽或命令横纵分屏、多光标、代码折叠、Sticky Scroll、顶部面包屑导航、大文件/二进制安全只读提示；
   - 自动映射 JetBrains Islands Dark/Light 主题到 Monaco 主题（背景与 `--kiana-island` 严格融合，无违和黑块/白边）。
2. **`lspBridge.ts`（Monaco ↔ 共享 `kiana-host` LSP WebSocket 桥）**：
   - 完整实现文档生命周期同步：`didOpen` → 120ms 防抖增量 `didChange` → `PUT /file` + `didSave` → `didClose`；
   - 注册全套 Monaco Providers：Completion（含 resolve）、Hover、Definition / TypeDefinition / Implementation / References（`F12` / `Cmd+B`）、DocumentSymbol（驱动 `Alt+7` Structure 树 + 面包屑）、Rename（`Shift+F6` 含 `prepareRename` + 多文件预览确认）、CodeAction（`Alt+Enter` Quick Fix）、Diagnostics 实时波浪线与 `Alt+6` Problems 面板联动；
   - 在 `ProblemsVerifyPanel.tsx` 支持点击任意诊断行跳转对应行号，以及一键「交给 Kiana 修复」（向当前会话发出带 `file_range` 锚点的精准指令）。
3. **人机并发编辑保存冲突状态机（§13.2）**：
   - 在 `editorStore.ts` 严格实现 `Clean(E1) → Dirty(base=E1) → Conflict(local vs disk=E2)` 状态机；
   - 当收到 `workspace.fs_changed` / `cockpit.file_touch` 且本地无脏改时：无感热刷新缓冲区并更新 ETag；
   - 当本地有未保存修改且磁盘已被 Agent 改写（或 `PUT /file` 返回 `409 E_ETAG_CONFLICT`）时：顶部弹出非破坏性三向合并条（提供「加载 Agent 版」「保留我的版」「打开对比合并」），绝不静默覆盖用户代码。
4. **Agent Gutter 足迹高亮 + 选中代码快捷协同条**：
   - 消费 `cockpit.file_touch` 与 `GET /file` 返回的 `agent_hunks`，在 Monaco 装订线绘制彩色竖条（新增绿 `--kiana-gutter-agent-add`、修改蓝 `--kiana-gutter-agent-mod`、过期黄 `--kiana-gutter-agent-stale`）；
   - 悬浮 Gutter 展示修改者、步骤号、决策理由摘要、一键「撤销此块」与「针对此块批注」；
   - 选中代码时提供浮动快捷操作（`Cmd+L` 引用进对话、`Cmd+I` 行内改写请求、添加审查批注）。

## 验收命令与证据输出
1. `(cd desktop/ui && npm run build && npm test)` 退出 0；
2. `desktop/ui/tests/unit/editor_lsp.test.ts` 覆盖：ETag 冲突状态机全部转移路径（无冲突热刷 / 脏态冲突 / 409 响应）、`lspBridge` 协议映射、Agent Gutter 装饰生成与选中代码锚点构造；
3. `python3 scripts/check_desktop_isolation.py` 退出 0；
4. 完整验证记录写入 `docs/plans/slices/U2-S2_result.md`。
