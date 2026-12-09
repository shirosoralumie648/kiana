# Slice `U3-S3`: 退役 TUI 700KB 历史巨石 Selector 与遗留彩蛋 + 7 类终端矩阵与延迟实测

## 上位依据
- [docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) §5、§9（`UI-09`、`UI-10`、`UI-12`）
- 前置已完成：`U3-S2`（`CommandPalette` + `BottomPane` + `cockpit/**` 已 100% 承接全部交互能力）。

## 精确可写路径（严格边界）
- `crates/kiana-interactive/src/components/**`
- `crates/kiana-interactive/src/interactive_mode/**`（仅清理已退役组件的引用与切换路由）
- `crates/kiana-interactive/src/lib.rs` / `index.rs`（清理退役导出）
- `crates/kiana-coding-agent/tests/**`（7 类终端矩阵、CJK IME/Diff 与启动延迟实测）
- `docs/plans/slices/U3-S3_result.md`

**严禁修改**：根 `Cargo.toml`/`Cargo.lock`、`.config/arch-ratchet.json`（禁止放宽，只允许删除旧巨石文件使代码更干净）；严禁执行 git 写命令。

## 核心交付要求
1. **彻底移除遗留彩蛋与非产品模块**：
   - 删除 `easter_egg_3d.rs`、`armin.rs`、`earendil_announcement.rs`（以及相关测试与命令入口，确保全仓编译干净无悬空引用）。
2. **下线 6 大旧巨石 Selector（净减 >700KB 历史债）**：
   - 先逐项核对 `settings_selector`、`tree_selector`、`session_selector`、`config_selector`、`permissions_dialog`、`tasks_dialog` 对应命令/快捷键 100% 路由至 `U3-S2` 的 `CommandPalette` / `BottomPane` / `cockpit/model_manager`；
   - 删除或精简替换旧巨石文件，顺带清零 `crates/kiana-interactive/` 内所有剩余 CPO 红线违规。
3. **7 类终端矩阵 + CJK + 启动性能实机回归（`crates/kiana-coding-agent/tests/**`）**：
   - 覆盖 7 类终端环境模拟（`xterm-256color` + `COLORTERM=truecolor`、16 色 `TERM=xterm`、`NO_COLOR=1`、`TERM=dumb`、窄屏 60×20、tmux/screen、`non-CSI-u` 键序列 + `Tab` 带意见拒回）；
   - 验证 CJK 宽度对齐、中文词级 Diff 与硬件光标定位（`CJK-01`）；
   - 实测编译后的 `kiana --help` 冷/热响应时间（目标 < 15ms）与 TUI 首帧渲染耗时（目标 < 100ms），如实记录实测数据。

## 验收命令与证据输出
1. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 COLORTERM=truecolor cargo clippy -p kiana-interactive -p kiana-coding-agent --all-targets -- -D warnings` 退出 0；
2. `CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=2 COLORTERM=truecolor cargo nextest run -p kiana-interactive -p kiana-coding-agent` 全绿；
3. `python3 scripts/check_architecture.py && python3 scripts/check_cpo_redlines.py --check` 退出 0，且统计 `crates/kiana-interactive/` 内 `--strict` CPO 违规为 0；
4. 净减字节数统计、7 类终端矩阵表与延迟实测记录写入 `docs/plans/slices/U3-S3_result.md`。
