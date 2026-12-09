# Slice `W21-S11`: `kiana-interactive` PRD Stage 0 交互止痛针与 CPO 红线归零（`PM-01/04/05/06/07` + 0 CPO 红线）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-interactive/**` 与结果报告 `docs/plans/slices/W21-S11_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `--no-default-features` 与 `--target x86_64-pc-windows-msvc` 编译检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-interactive.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §15.2–15.4 `kiana-interactive` 行。

## 2. 核心整改清单（`PM-01/04/05/06/07` + 清零 `kiana-interactive` 全部 14 处 CPO 静态红线）
1. **`PM-01` [Must-Have] 危险审批卡非 CSI-u 通用确认键 + 全审批 `Tab` 带意见拒回**：
   - 在不依赖 CSI-u 的经典终端（macOS Terminal.app / tmux / SSH）为高危审批卡提供通用安全确认键（如 `Ctrl+Y` 或清晰标示的安全确认按键，不再锁死仅靠 `Ctrl+Enter`），并让全部审批卡支持 `Tab` 附带纠偏意见退回给模型。
2. **`PM-04` [Quick-Win] `Ctrl+C` 1500ms 窗口与首按即提示**：
   - 将双击 `Ctrl+C` 退出窗口从 500ms 延长至 1500ms，且首次按下立即在状态提示区反馈“再按一次 Ctrl+C 退出”（绝不再静默无反应）。
3. **`PM-05` [Quick-Win] 未知 `/` 命令本地拦截 + `/clear`、`/exit` 习惯别名**：
   - 拦截未知斜杠命令并在本地给出拼写纠错建议（`Did you mean ...?`），绝不直接发给 LLM 烧 Token；内置支持高频习惯别名 `/clear`（清屏/新会话引导）与 `/exit`（安全退出）。
4. **`PM-06` [Quick-Win] 发送失败乐观消息自动撤销并回填输入框**：
   - 发送失败时自动撤销卡在消息流上方的假乐观气泡（消除无法点击的假 `(重试)` 标签），将原文无损回填至输入框方便用户直接编辑或按 Enter 重试。
5. **`PM-07` [Quick-Win] `/help` 首页瘦身、去内部死路径并支持按 Enter 直接执行**：
   - 精简 `/help` 首页（优先展示核心高频命令与快捷键，移除本地仓库死路径与 17 条内部 Workbench 噪音），支持上下选中后按 Enter 直接填入/执行。
6. **清零 `crates/kiana-interactive/src/**` 全部 14 处 CPO 静态红线命中**：
   - 清除 `interactive_mode/startup.rs:138` 裸 `println!`；
   - 彻底清除 `workbench/core/commands.rs`、`workbench/operations/governance.rs`、`workbench/review/contract.rs` 中全部 13 处暴露给用户的 `WP21` / `WP15` / `docs/plans/...` 内部里程碑代号与研发路径！
   - 验证 `python3 scripts/check_cpo_redlines.py --check --strict --json` 中 `crates/kiana-interactive/` 违规数为 **0**！

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-interactive -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-interactive --no-default-features
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-interactive --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-interactive --all-targets -- -D warnings
unset NO_COLOR && export TERM=xterm-256color COLORTERM=truecolor RUST_MIN_STACK=16777216 && CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-interactive --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
