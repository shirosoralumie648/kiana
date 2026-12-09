# Slice `W22-S2`: `kiana-tui` Stage 1 全量闭环（备用屏智能选字 `softWrap`/`noSelect`、诚实剪贴板、中文 IME 硬件光标、经典终端无障碍降级与防撞键 · `TUI-PM-01/02/04/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-tui/**` 与结果报告 `docs/plans/slices/W22-S2_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）；**必须继续通过 `--no-default-features` 与 `--target x86_64-pc-windows-msvc` 零错误零警告检查**！
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-tui.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §10.1 & §15.4 `kiana-tui` 行。

## 2. 核心整改清单（`TUI-PM-01/02/04/08/09/10` 全清，直击 7 类真实终端矩阵！）
1. **`TUI-PM-01` [Must-Have] 备用屏智能选字（`softWrap` 位图 + `noSelect` 掩码 + 运行期切回原生选字）**：
   - 在备用屏单元格/行元数据中维护 `softWrap`（软折行续行标记）与 `noSelect`（边框/行号/装饰列掩码），拖拽选字复制时自动还原被软折行切断的长命令/URL、剔除 `noSelect` 边框与装饰字符、修剪无意义尾随空格，并修复选区视觉反转花屏；
   - 提供运行期一键切换备用屏鼠标捕获 ↔ 终端原生选字的切换原语与清晰状态查询。
2. **`TUI-PM-02` [Must-Have] 诚实剪贴板（`tmux` / SSH / Wayland 自适应，OSC 52 永不谎报成功）**：
   - 完善剪贴板写入策略：优先系统原生剪贴板工具（Wayland `wl-copy`、X11 `xclip`/`xsel`、macOS `pbcopy`、Windows/WSL `clip.exe`），在 SSH/`tmux` 无原生剪贴板时回退 OSC 52（在 `tmux` 下按需包裹 DCS passthrough `ESC P tmux;... ESC \`）；
   - 返回精确的 `ClipboardOutcome`（`Copied` / `SentOsc52Unconfirmed` / `Unavailable { reason }`），严禁对未确认的 OSC 52 谎报确定成功！
3. **`TUI-PM-04` [Must-Have] 中文 IME 硬件光标 + 无障碍与经典终端降级**：
   - 默认开启真实终端硬件光标定位（确保中文/日文/韩文输入法候选窗精准跟随光标而非飞到屏幕角落）；
   - 完整尊重 `NO_COLOR`、16 色 / Apple Terminal / `tmux` 降级防黑底（避免强制注入不兼容真彩黑背景）；
   - 支持 `KIANA_REDUCED_MOTION`（注意若引用生产 `KIANA_*` 环境变量字面量，先检查 `crates/kiana-config/src/settings/env_registry.rs` 是否已登记，如未登记请同时在报告中明确标注以便主控在 Gate 同步登记到 `env_registry.rs`！）使加载器切为低频静态帧。
4. **`TUI-PM-08/09/10` [Should/Nice-to-Have] 防撞键默认值、粘贴折叠预览与多协议桌面通知**：
   - 审视并补充 macOS 笔记本 / 传统 SSH 友好备选键位，避免核心导航撞系统快捷键或强依赖缺失物理键；
   - 为折叠粘贴标记（`[paste #N]`）支持展开预览与对称删除，对无括号粘贴环境的突发多行输入提供防误提交缓冲保护；
   - 封装多协议桌面通知（OSC 99 / OSC 777 + `tmux` passthrough + 静默防蜂鸣）并确保 18–60 列极窄与极矮分屏布局安全排版不越界不 panic。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tui -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --no-default-features
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tui --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tui --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
