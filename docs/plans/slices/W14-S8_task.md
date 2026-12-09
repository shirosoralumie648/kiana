# Slice W14-S8: `kiana-tui` — 清零 2 项 P0 (`TUI-001/002`) + 渲染性能/Windows ConPTY/无障碍/IME 修复 (`TUI-003~006`)

## 背景与范围
- 负责 crate：`crates/kiana-tui`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；`crates/kiana-tui/Cargo.toml` 仅允许在本任务明确要求时调整既有可选 `native` 聚合特性而不新增任何依赖）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-tui.md`（重点 `TUI-001`~`006`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`TUI-001` [P0]：消除 `TuiMainScreen` 超宽行 / 写盘失败直接 panic 毁终端**
   - 彻底移除 `src/main_screen.rs` 对超宽非图像行调用 `crash_line_exceeds_width` 触发 `panic!` 的行为：统一改为 `truncate_to_width(&line, width, "", false)` 并在末尾补 `\x1b[0m`（与 `alt_screen/render.rs` 对齐），在内部记录告警计数而非杀死用户会话；
   - `log_redraw` / `write_debug_dump` 文件系统失败改为静默降级或返回 `io::Result`，绝不 panic；
   - 任何错误/异常退出路径确保**先恢复终端状态，再输出诊断/写盘**！
2. **`TUI-002` [P0]：激活原生平台层并补强原生剪贴板与 Worker panic 恢复**
   - 核对 `crates/kiana-tui/Cargo.toml`（主控已在 Prep 阶段或可由本切片确保 `native` 聚合在对应目标平台真正开启 `x11`/`darwin`/`win32`；注意验证 `cargo check -p kiana-tui --all-targets` 与 `--no-default-features` 均通过且不修改 `Cargo.lock`！）；
   - 确保 `src/native/` Worker 线程具备 panic 捕获恢复，防止剪贴板/修饰键后台线程意外崩溃导致主界面永久卡死。
3. **`TUI-003`/`004`/`005`/`006` [P1]：热路径去 O(N²)、Windows ConPTY VT 恢复、`NO_COLOR`/无障碍与 IME/CJK 修复**
   - `BoundedTerminalWriter` 维护增量 `utf16_count` 消除 O(N²) 扫描；`main_screen.rs` 直接切片引用比较去除无谓 clone；
   - 修复 Windows `terminal.rs`：进入 raw mode 前启用 `ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING`，保存原始 stdin/stdout 控制台 `DWORD` 模式并在退出时精确还原；
   - 新增轻量 `AccessibilityCapabilities` / `ColorPolicy`（识别 `NO_COLOR`、`FORCE_COLOR`、`REDUCE_MOTION`、`KIANA_ACCESSIBLE`）；
   - 修复 `components/editor/navigation.rs::move_to_visual_line` 按 `visible_width` 终端显示列对齐 CJK 上下键移动，修复 `keys.rs` `match_csi_u` 可选 `;text` 参数与 `mod=0` 下溢防护。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-tui -- --check
cargo check -p kiana-tui --all-targets
cargo clippy -p kiana-tui --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-tui --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W14-S8_result.md`。
