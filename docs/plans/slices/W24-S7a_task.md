# Slice `W24-S7a`: `desktop/ui/` 桌面三栏多代理指挥台与 Multi-Buffer 逻辑分组 Diff 审查台（纯前端 TS/React，不改动 Rust）

## 1. 严格边界与禁令
- **唯一可修改路径**：`desktop/ui/**` 与结果报告 `docs/plans/slices/W24-S7a_result.md`。
- **绝对禁止修改**：`desktop/src-tauri/**`、`crates/**`、任何 `Cargo.toml`/`Cargo.lock`、`package.json`（禁止新增 npm 依赖！）；禁止任何 `git` 写操作；**必须继续通过 `python3 scripts/check_desktop_isolation.py`（零核心算法外溢/零绕过协议）与 `npm run build` (`tsc --noEmit && vite build`) + `npm test`！**
- **权威参考**：完整阅读 `docs/specs/KIANA_MASTER_PRD_v2.md` §9.2（Desktop 三栏指挥台 + Multi-Buffer 逻辑分组 Diff + Move Detection + 批量行内批注 + Toast Undo + Sidecar 断连只读/Resync）与现有 `desktop/ui/src/App.tsx`、`desktop/ui/src/components/`、`desktop/ui/src/viewmodels/`、`desktop/ui/src/i18n/`、`desktop/ui/tests/`。

## 2. 核心设计清单
1. **三栏多代理监工指挥台布局（`desktop/ui/src/components/` & `viewmodels/`）**：
   - **左栏 Command / Work Tree**：多 Worktree Spaces 切换器 + Work 列表（**`NeedsApproval` / 待审项自动置顶高亮** + 徽标计数）+ Automations / 定时任务 Inbox 分区；
   - **中栏 Conversation + Lakeview 折流 + Inline Diff**：折叠高噪工具日志为 10 秒秒懂 Lakeview 阶段流，关键变更内联预览；
   - **右栏 Auxiliary Pane（多标签辅助抽屉）**：
     - **Artifacts 预览与划选段落行内批注**（支持选中行/段添加批注并统一回传）；
     - **Subagents / Terminals / ContextRevision** 实时状态视图（展示子代理进度、终端会话与上下文版本号）。
2. **Multi-Buffer 逻辑分组 Diff 审查台（新建 `desktop/ui/src/viewmodels/diff_review.ts` + UI 组件）**：
   - **Logical Diff Grouping**：将跨文件 Diff 按逻辑变更组（如功能模块/关联测试/配置）自动归组，告别纯字母序文件列表；
   - **Move Detection**：识别跨位置或跨文件移动代码块并给出清晰 Move 标记（不误标为大段红删绿增）；
   - **Hunk 级留/拒（Keep / Reject）+ Toast Undo**：每个 Hunk 支持单点保留或回退，撤销操作触发可恢复 Toast Undo 条；
   - **批量行内评论打包回传**：支持在多个文件/Hunk 上累积行内批注，一键打包生成结构化修订意见反馈给主 PM / Agent。
3. **Sidecar 断连只读保护、水位 Resync 与完整自救按钮 + 双语 i18n**：
   - 当 Sidecar 断连时自动切入**只读浏览模式**（保留历史对话/Diff/Artifacts 可读，禁用危险写操作并展示重连退避状态与一键 Resync 按钮）；
   - 补齐所有新增文案的中/英双语 i18n 键（与现有 `desktop/ui/src/i18n/` 测试对齐，严禁缺键或硬编码未翻译文本）。
4. **全面单元测试（`desktop/ui/tests/`）**：
   - 补齐覆盖三栏 `NeedsApproval` 置顶排序、Multi-buffer 逻辑分组、Move Detection、Hunk 留/拒 + Toast Undo、批量行内批注打包、断连只读状态与双语 i18n 完整性的测试。

## 3. 验收命令（全部必须退出 0）
```bash
cd /home/ctyun/code/kiana/desktop/ui && npm test
cd /home/ctyun/code/kiana/desktop/ui && npm run build
cd /home/ctyun/code/kiana && python3 scripts/check_desktop_isolation.py
```
