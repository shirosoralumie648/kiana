# Slice `U1-S2`: 将 OpenCode（MIT）UI 底座搬运改造至 `desktop/ui/`，落地 JetBrains Islands 主题、四边 Tool Strip 骨架与 7 大透明驾驶舱组件（含 6 态 Lab）

## 1. 严格边界与禁令
- **唯一可修改路径**：`desktop/ui/**` 与结果报告 `docs/plans/slices/U1-S2_result.md`。
- **绝对禁止修改**：任何 Rust 文件、`Cargo.toml`、`Cargo.lock`、`desktop/src-tauri/**`、`reference_project/**` 或其他目录；禁止任何 `git` 写操作。
- **权威依据**：
  - `docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md` §1、§2、§3、§4、§10、§11
  - `reference_project/opencode/`（MIT License，只读参考/搬运源）
  - `scripts/check_desktop_isolation.py` 与 `scripts/check_i18n_catalog.py`（**必须全部退出 0！**）

## 2. 核心交付清单
1. **升级 `desktop/ui/` 工程底座（SolidJS + Vite + Tailwind v4）**：
   - 将 `desktop/ui/` 从旧的裸 React 表单壳升级为 **SolidJS 1.9 + Tailwind CSS v4 + `@kobalte/core` + `@pierre/diffs` + `fuzzysort` + `marked`** 现代桌面 IDE 前端工程（同时为 U2 预留 `monaco-editor` 与 `ghostty-web` 接入位，如果网络可安装且打包流畅可直接装入并验证构建；若某个外部 git 依赖受网速/环境限制，先提供干净的接口封装与可替换适配层并明确在报告中说明）；
   - **严禁引入** `@sentry/*`、`@opencode/*`、`@hona/strobe`、`effect`、`qr-scanner`；
   - **零上游品牌残留**：全目录 `desktop/ui/src/**` 与 `dist/**` 严禁出现 `opencode.ai`、`@opencode/`、`sst.dev`、`sentry.io`、`OpenCode` 字样。
2. **搬运与重构 `src/kit/`（源自 `reference_project/opencode/packages/ui` MIT）与 `kiana-islands.json` 默认主题**：
   - 落地完整的主题引擎与默认主题 **`kiana-islands.json`（Dark 默认 / Light 可切）**，精确落实规格 §10.1 的全部 `--kiana-*` 浮岛、圆角、边框、脉冲状态灯、思路卡与 Agent Gutter 语义变量；
   - 同时搬运至少 8 套精选 OpenCode MIT 主题（如 `catppuccin`、`tokyonight`、`github`、`nord`、`onedarkpro`、`gruvbox`、`vesper`、`flexoki`）并补齐高对比度/色盲友好主题；
   - 封装高质量无障碍基础组件（Button / Badge / Card / Collapsible / Dialog / Tooltip / Tabs / ContextMenu / Toast / SplitPane / Icon）。
3. **落地 JetBrains Islands 四边 Tool Window Strip 工作台壳（`src/ide/WorkbenchShell.tsx`）**：
   - 顶部 Main Toolbar（项目/Worktree 切换器 + **Mission Pulse Bar** + 3 套布局预设 `双焦点/专注IDE/多Work指挥` + `Shift×2` Search Everywhere 入口 + 主题/语言切换）；
   - 左侧极简图标条（`Alt+1` Project 文件树 / `Alt+2` Works & Fleet 树 / `Alt+7` Structure 大纲）与可拖拽调宽抽屉；
   - 主区多标签工作区（代码/Diff/审查标签页 + 右侧可开关 Agent Cockpit 透明执行流）；
   - 底部极简图标条（`Alt+6` Problems & Verification / `Alt+9` Local Changes & Diff / `Alt+F12` Terminal / Context X-Ray）与紧凑 IDE Status Bar；
   - **零退出欢迎态**：不再用空 `Choose or create Work` 拦路，未连接或无目录时展示干净的 JetBrains 浮岛欢迎页（打开本地目录 / 最近项目 / 配置模型或连本地 Daemon）。
4. **落地 7 大透明驾驶舱一等公民组件（`src/cockpit/`）与 6 态隔离画布（`src/lab/CockpitLab.tsx`）**：
   - `MissionPulseBar.tsx`（目标/阶段/6 态灯/并发 Worker 胶囊/预算条/暂停急停）
   - `PlanDagDrawer.tsx`（WBS 步骤进度/阻塞/重规划历史/步骤批注）
   - `ExecCellGroup.tsx`（Codex 风格连续只读探索折叠行 + 展开明细）
   - `DecisionCard.tsx`（结论/舍弃备选/可点击 `file:line` 与 `[STALE]` 标/失败转向/行内纠偏入口）
   - `InlineApprovalCard.tsx`（精确命令与路径/风险分级/CAS 防冲突/带意见拒绝，严禁泄漏敏感 `args` 且遵守 `check_no_approve_in_shell` 红线）
   - `FourLayerAcceptance.tsx`（Run / Receipt / Verification / Settlement 四层物理隔离，严禁把 `Unverified` 显示为完成）
   - `ContextXRayPanel.tsx`（规则/计划/记忆/文件/历史分桶 Token 占比条 + 7 层 System Prompt 透视 + 排除记忆/Pin 文件操作）
   - 提供可访问的 `?lab=1` Component Lab 视图，展示上述 7 组件在 **Dark / Light / 长中文 CJK / 960px 窄屏 / 加载与空态 / 报错与断连只读态** 下的真实渲染。
5. **保持 i18n 与隔离门禁 100% 兼容**：
   - 完整维护 `desktop/ui/src/i18n/en.json` 与 `desktop/ui/src/i18n/zh-CN.json`（全双语键 1:1 对齐，通过 `python3 scripts/check_i18n_catalog.py`）；
   - 编写完整的单元与组件测试（覆盖主题解析、Store 状态机、布局切换、6 态组件渲染、i18n 键覆盖与 `Submitted ≠ Accepted` 不变量）。

## 3. 验收命令（全部必须退出 0）
```bash
(cd desktop/ui && npm run build && npm test)
python3 scripts/check_desktop_isolation.py
python3 scripts/check_i18n_catalog.py
python3 - <<'PY'
import re
from pathlib import Path
bad = re.compile(r"opencode\.ai|@opencode/|sst\.dev|sentry\.io|\bOpenCode\b")
hits = []
for p in Path("desktop/ui/src").rglob("*"):
    if p.is_file():
        txt = p.read_text(encoding="utf-8", errors="ignore")
        if bad.search(txt):
            hits.append(str(p))
assert not hits, f"Upstream brand/telemetry leftovers found: {hits}"
print("OK: 0 upstream brand leftovers in desktop/ui/src.")
PY
```
将完整交付清单、依赖变化、测试结果与截图/验证说明写入 `docs/plans/slices/U1-S2_result.md`。
