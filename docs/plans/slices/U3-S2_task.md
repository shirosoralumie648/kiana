# Slice `U3-S2`: TUI 同构换壳（Top Pulse / Codex `ExecCell` / 思路卡 / `Ctrl+B` Inspector / 统一 `BottomPane` / `Ctrl+K` 命令面板）

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §5、§9（`UI-09`、`UI-10`）、§10.2
- 前置已完成：`U3-S1`（`kiana-theme` 新增 8 个 Islands/驾驶舱可选 Token 与 `islands-dark`/`islands-light` 主题）及 `W22-S2`（`kiana-tui` 底层软折行选字/剪贴板/硬件光标）。
- 顺带收口 `W20-S16a` 提示的下游对齐：`kiana-interactive` 内 `/release-notes all` 文本与 JSON 快照预期同步匹配 `kiana-core` 最新降序语义与参数提示。

## 精确可写路径（严格边界）
- `crates/kiana-interactive/src/cockpit/**`（新建小模块，每个文件生产代码 ≤ 600 行、单函数 ≤ 120 行）
- `crates/kiana-interactive/src/interactive_mode/**`
- `crates/kiana-interactive/src/workbench/operations/i18n.rs`
- `crates/kiana-interactive/tests/**`（含更新 `/release-notes` 快照测试）
- `docs/plans/slices/U3-S2_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`、`crates/kiana-theme/**`、`crates/kiana-interactive/src/components/**`（退役巨石 selector 留给 `U3-S3` 以保持单切片清晰边界）；严禁执行 git 写命令。

## 核心交付要求
1. **六大精简透明驾驶舱视图模块（`crates/kiana-interactive/src/cockpit/**`，全部使用 `U3-S1` 新 Token 且自带 `NO_COLOR`/窄屏降级）**：
   - `pulse_bar.rs`：顶部 1 行 Mission Pulse Strip（模式徽标 + 目标/阶段 + 状态灯 + `requested → effective` 档位 + 耗时/费用），支持 60–160 列渐进裁剪，零换行炸屏；
   - `exec_cell.rs`：Codex 风格连续探索折叠单元（合并连续只读 `read`/`grep`/`find`/`lsp` 为 ≤ 3 行摘要，按快捷键可展开详情）；
   - `decision_card.rs`：结构化思路/决策卡（结论 + 放弃备选 + `file:line` 依据 + `[STALE]` 标识 + `[s]` 行内纠偏入口）；
   - `inspector_drawer.rs`：`Ctrl+B` 切换右侧 Inspector 抽屉（4 视图：Plan/DAG 进度、Changes 改动列表、四层验收状态条严守 `Submitted ≠ Accepted`、Context X-Ray 分桶 + 7 层 System Prompt 摘要）；
   - `bottom_pane.rs`：5 级抢占式统一底部槽（优先级：首跑零退出模型向导 > 危险/权限审批 > 澄清提问 > 行内纠偏 > Composer 输入），完整兼容非 CSI-u 终端与 **`Tab` 带意见拒回**；
   - `command_palette.rs`：`Ctrl+K` 模糊命令面板（覆盖模型切换、主题、模式、会话、任务、权限、配置与 `/context inspect`），为 `U3-S3` 下线旧 700KB 巨石 selector 做好 100% 功能承接。
2. **主屏流式保留原生滚动与选字复制**：
   - 默认主屏流式输出，确保终端原生选字与滚动可用；全屏 Diff / 长文档查看按需进入备用屏并干净还原；
   - 修复 `kiana-interactive` 内因 `W20-S16a` `changelog.rs` 降序化导致的 `/release-notes all` 文本/JSON/参数提示测试回归。
3. **双语与红线**：
   - 新增 TUI 文案同步补齐 `workbench/operations/i18n.rs`（`en` / `zh-CN`），保持 `scripts/check_i18n_catalog.py` 通过；
   - 全新模块 0 ratchet 违规、0 serde 违规、0 CPO 违规。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 COLORTERM=truecolor cargo clippy -p kiana-interactive --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 COLORTERM=truecolor cargo nextest run -p kiana-interactive` 全绿；
3. `python3 scripts/check_architecture.py && python3 scripts/check_i18n_catalog.py && python3 scripts/check_cpo_redlines.py --check` 退出 0；
4. 完整报告写入 `docs/plans/slices/U3-S2_result.md`。
