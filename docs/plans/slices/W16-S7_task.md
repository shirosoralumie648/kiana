# Slice W16-S7: `kiana-theme` — 清零 2 项 P0 (`THEME-001` 路径穿越 + `THEME-002` 100ms 启动超时与 `pump()`) + `NO_COLOR`/无障碍/防 NaN (`THEME-003/005`)

## 背景与范围
- 负责 crate：`crates/kiana-theme`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-theme.md`（重点 `THEME-001/002/003/005`）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`THEME-001` [P0 · 主题名路径穿越与任意 JSON 泄露封堵]**：
   - 在 `load_theme_json`、`set_theme` 与 `start_theme_watcher` 拼路径前严格校验主题名：禁止包含 `'/'`、`'\'`、`'\0'`、`".."` 与路径前缀（`Path::new(name).components()` 仅允许单个 `Component::Normal`）；
   - 打开文件后复核规范路径仍在 `custom_themes_dir` 内；违规与不存在统一返回 `ThemeError::new(format!("Theme not found: {name}"))`，消除存在性侧信道与任意 JSON 键名/片段泄露！
2. **`THEME-002` [P0 · 消除启动期 100ms 空转与补齐 `InteractiveThemeController::pump()` 可驱动性]**：
   - 审查 `src/theme_controller.rs` 的 OSC 颜色查询与 `pump()` 流程：无真实交互终端或非 TTY 时立即跳过 100ms 阻塞等待；明确提供非阻塞事件驱动的 `pump()` 合约与测试（验证 DEC 2031 明暗切换和延迟重绘正常触发，供 Wave 18 `kiana-interactive` 直接调用！）。
3. **`THEME-003`/`005` [P1]：语法高亮锁优化、`NO_COLOR`/Ansi16 降级与 `system_theme.rs` NaN/WCAG 修复**
   - 在 `build_cli_highlight_theme` 捕获 `&Arc<Theme>` 消除每 token 全局读锁并补齐 `"default"` scope 映射，增加高亮字节/行数/单行长度熔断护栏；
   - 扩展 `TerminalColorMode` 尊重 `NO_COLOR`（非空即关闭 ANSI 颜色）与 `TERM=dumb`；
   - 修复 `src/system_theme.rs:1407-1409` 的 `NaN` panic、`with_text_contrast` 松弛分支被 `continue` 跳过 4.5:1 WCAG 校验的 Bug 以及无背景选区隐身问题！

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-theme -- --check
cargo check -p kiana-theme --all-targets
cargo clippy -p kiana-theme --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-theme --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W16-S7_result.md`。
