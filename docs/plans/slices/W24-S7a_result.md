# W24-S7a 实施与验收报告

本切片在纯前端范围（`desktop/ui/**`）内完成了桌面三栏多代理指挥台、Multi-Buffer 逻辑分组 Diff 审查台、Sidecar 断连只读保护与指数退避 Resync/重启自救，以及中英双语 i18n 补齐与测试收口。本次收口未修改任何 Rust 代码、`desktop/src-tauri/**`、`crates/**`、`package.json` 或锁文件，未执行任何 `git` 写操作。

## 1. 根因修复与收口改动

1. **修复 `tests/protocol_state.test.ts` 全量 14 个 `foreground replay` 用例失败**：
   - **根因**：`desktop/ui/src/state/store.ts` 的 `installSnapshot()` 在构造 `snapshot` 对象时无条件写入 `command_spaces` 属性；当协议回放快照不含该字段时，对象上残留自有属性 `command_spaces: undefined`，与 `protocol/fixtures/expected/*.json` 在 `assert.deepStrictEqual` 下不等。
   - **修复**：改为仅在 `command_spaces !== undefined` 时条件展开写入（`...(command_spaces !== undefined ? { command_spaces } : {})`），既严格兼容 Control Plane v3 回放夹具，又在宿主传入多 Space 数据时完整保留。
2. **补齐三栏指挥台响应式 CSS 布局与 Lakeview 前台阶段轨迹接线**：
   - `desktop/ui/src/styles.css`：补齐 `.console-grid`（`<1024px` 单栏、`>=1024px` 双栏、`>=1280px && >=600px` 左/中/右三栏网格）、`.console-center`、`.console-right`、`.console-work-header`、`.console-diff-pane`、`.console-patch-import`、`.console-work-lens`、`.console-recovery` 与 `.console-recovery-actions` 样式，解决三栏容器缺少网格规则的问题。
   - `desktop/ui/src/App.tsx` 与 `desktop/ui/src/components/WorkConsole.tsx`：接入 `recordConversationPhases()` 追踪实时前台阶段跃迁（按 `session_id` 隔离），当会话未携带完整细粒度活动日志时将观测到的阶段流注入 Lakeview 面板。
   - `desktop/ui/src/routes/WorkbenchRoute.tsx`：为 `input.translate` 提供回退翻译器，避免缺省时非空断言抛错。
3. **补齐 Sidecar 恢复、Work Review 工具与双语 i18n 完整性单测**：
   - 新增 `desktop/ui/tests/sidecar_recovery.test.ts`，覆盖指数退避重连调度（`250ms -> 500ms ...`）、手动 `resync()` / `restart()`、断连只读保护与失败状态回显、恢复快照后清空退避、`command_spaces` 存在性行为、`work_review.ts` 证据与 Diff 抽取，以及新增 6 组命名空间（`console.*`、`command.*`、`lakeview.*`、`conversation.*`、`diff_review.*`、`auxiliary.*`）的双语键存在性与位置占位符顺序一致性。

## 2. 需求逐项核查

| 需求项 | 实现文件与验证状态 |
| --- | --- |
| 左栏 Command / Work Tree（多 Worktree Spaces、`NeedsApproval` 置顶高亮 + 计数徽标、Automations / Inbox 分区） | `src/viewmodels/command_console.ts`、`src/components/CommandPane.tsx`、`src/components/commandConsole.css`；`tests/command_console.test.ts` 验证待审批置顶排序、共享审批去重计数与自动化收件箱分区。 |
| 中栏 Conversation + Lakeview 折流 + Inline Diff | `src/viewmodels/command_console.ts`、`src/components/ConversationPane.tsx`、`src/components/WorkConsole.tsx`、`src/App.tsx`；工具调用折叠为阶段流（可展开详情与较早阶段），关键变更内联预览并锚定至 Diff 审查区。 |
| 右栏 Auxiliary Pane（Artifacts 划选段落行内批注 + Subagents / Terminals / Background Tasks / ContextRevision） | `src/viewmodels/auxiliary_pane.ts`、`src/components/AuxiliaryPane.tsx`、`src/components/AuxiliaryPane.css`；`tests/auxiliary_pane.test.ts` 验证跨段落 UTF-16 选区锚定、版本绑定与子代理树（含孤儿/环路）安全投影。 |
| Multi-Buffer 逻辑分组 Diff + Move Detection + Hunk 级 Keep/Reject + Toast Undo + 批量行内批注打包回传 | `src/viewmodels/diff_review.ts`、`src/components/DiffReview.tsx`、`src/components/DiffReview.css`、`src/viewmodels/work_review.ts`；`tests/diff_review.test.ts` 验证模块/测试/配置逻辑归组、跨文件与同文件 Move Detection、单点与全量留/拒及 Toast Undo、多文件带侧边/行范围/Hunk 锚点批量批注回传与只读保护。 |
| Sidecar 断连只读保护、水位 Resync 与重启自救按钮 | `src/state/store.ts`、`src/viewmodels/sidecar_recovery.ts`、`src/components/SidecarRecovery.tsx`、`src/api/client.ts`；断连或需重同步时保持历史快照可读、禁用写命令，展示 `as_of_seq`、宿主状态、重试退避间隔，并提供 `Resync snapshot` 与 `Restart Sidecar` 真实 IPC 动作。 |
| 中/英双语 i18n 零缺键 | `src/i18n/en.json` 与 `src/i18n/zh-CN.json` 共 `368` 键 100% 对齐，静态与动态模板键全部存在且无缺键；`tests/protocol_state.test.ts` 与 `tests/sidecar_recovery.test.ts` 验证占位符集合与位置顺序一致。 |

## 3. 边界与已知限制

- 本切片严格限于纯前端 `desktop/ui/**`：
  - 多 Worktree Spaces（`command_spaces`）、扩展 `auxiliary` 字段（`subagents` / `terminals` / `backgroundTasks` / `contextRevision`）与 `conversation` / `patches` 在前端已具备完整数据结构消费、空态提示与手工导入统一差异文件兜底，宿主侧实时上报仍由 `desktop/src-tauri/**` / `kiana-host` 对应切片接线。
  - Diff / Artifact 批注回传在 `App.tsx` 中已接入 `submitPrompt` 与 `work.command`（`acceptance.replan`），并提供结构化 JSON 剪贴板复制兜底。

## 4. 验收命令与最终结果

```bash
cd /home/ctyun/code/kiana/desktop/ui && npm test
cd /home/ctyun/code/kiana/desktop/ui && npm run build
cd /home/ctyun/code/kiana && python3 scripts/check_desktop_isolation.py
```

| 验收命令 | 退出码 | 结果摘要 |
| --- | --- | --- |
| `cd /home/ctyun/code/kiana/desktop/ui && npm test` | `0` | 8 个测试文件共 **74/74 项通过**，0 失败、0 跳过（含 `tests/protocol_state.test.ts` 全量 14 个 `foreground replay` 夹具、`tests/command_console.test.ts`、`tests/diff_review.test.ts`、`tests/auxiliary_pane.test.ts`、`tests/sidecar_recovery.test.ts`、`tests/desktop_status.test.ts`、`tests/cloud_mesh_status.test.ts`、`tests/ui_views.test.ts`）。 |
| `cd /home/ctyun/code/kiana/desktop/ui && npm run build` | `0` | `tsc --noEmit` 零错误；`vite build` 转换 51 个模块并生成 `dist/index.html`、`dist/assets/index-*.css`（14.43 kB）与 `dist/assets/index-*.js`（344.84 kB）。 |
| `cd /home/ctyun/code/kiana && python3 scripts/check_desktop_isolation.py` | `0` | 输出 `OK: desktop remains isolated`，桌面隔离校验通过。 |
