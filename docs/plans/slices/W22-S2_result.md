# W22-S2 结果报告

本切片实现了 `kiana-tui` 的备用屏选字、分级剪贴板反馈、无障碍渲染、传统键位、粘贴保护和终端通知。逐项依据任务文件、crate 产品审计全文及主 PRD 第 10.1 节和第 15.4 节的 `kiana-tui` 行核对。

## 实现

| 项目 | 交付 |
| --- | --- |
| TUI-PM-01 | 备用屏渲染保留软折行续行标记和不可选列区间。拖选复制时按逻辑行还原命令和 URL，保留显式换行，剔除引用和表格边框、代码围栏、滚动条等已标记装饰及行尾补白。选区在支持的终端使用统一背景并保留文字前景。备用屏可通过 `Alt+O` 或 `Ctrl+\\` 切换原生选字，界面显示当前状态，嵌入方也可通过 `mouse_enabled()` 和 `set_mouse_enabled()` 查询和修改。 |
| TUI-PM-02 | 默认复制先按环境尝试 `wl-copy`、`xclip`、`xsel`、`pbcopy` 或 `clip.exe`。原生写入成功、发送 OSC 52、不可用分别返回 `Copied`、`SentOsc52Unconfirmed`、`Unavailable { reason }`。OSC 52 最多接收 75,000 个 UTF-8 字节。tmux 可用 DCS 透传，也可根据配置让 tmux 接收 OSC 52 或通过 `load-buffer -w` 交给声明剪贴板能力的客户端。三条路径都保留未确认状态。 |
| TUI-PM-04 | TUI 默认在输入位置显示硬件光标，并接受调用方显式关闭。主屏和备用屏都在输出时应用 `NO_COLOR`、ANSI 16 色和 256 色限制，Apple Terminal 和 tmux 使用相应的色彩降级。启用 `KIANA_REDUCED_MOTION` 后，加载器显示静态帧并停止动画计时器。 |
| TUI-PM-08 | 撤销补充 `Ctrl+_`。备用屏补充 `Alt+/` 搜索、`Alt+R` 上一匹配、`Alt+M/N` 跳转提示、`Alt+U/I` 整页、`Alt+H/L` 半页、`Alt+J/K` 逐行、`Alt+,/.` 到顶部或底部。旧 Windows 默认的 `Ctrl+F` 搜索覆盖编辑器向右移动，合并应用默认表时改用备用屏搜索键。用户显式自定义和解绑仍优先。Apple Terminal 的 Option 组合依赖终端启用 Meta 行为。 |
| TUI-PM-09 | 光标位于折叠粘贴标记时显示与宽度匹配的首行预览，可按 `Alt+E` 原位展开，再通过撤销恢复折叠。向前、向后、按词和按行删除同步维护粘贴登记与编号，剪切后可粘回原内容。终端按输入批次和实际到达时间识别传统粘贴，检测到的突发多行输入先缓冲，正常单字和 IME 上屏即时转发。 |
| TUI-PM-10 | Kitty 通知使用 OSC 99、ST 终止符和静音元数据。Ghostty 等终端走 OSC 777，其余使用 OSC 9，tmux 使用 DCS 封装。`KIANA_NOTIFICATIONS=off\|0\|false` 可关闭通知。窄屏表格在列宽不足时以逐条键值记录呈现。低于 18 行时收缩输入正文和补全列表，极矮时省略边框。 |

终端客户端仍可依据其设置丢弃通知和 OSC 52。tmux 禁用透传且只允许自身写剪贴板时，直接向终端交付 OSC 52 的路径可能不可用，界面维持未确认状态。协议依据见 [Kitty 桌面通知](https://sw.kovidgoyal.net/kitty/desktop-notifications/)、[Ghostty OSC 实现](https://github.com/ghostty-org/ghostty/blob/main/src/terminal/osc.zig)、[iTerm2 控制序列](https://iterm2.com/documentation-escape-codes.html)、[tmux 透传](https://github.com/tmux/tmux/wiki/FAQ#what-is-the-passthrough-escape-sequence-and-how-do-i-use-it)和 [tmux 剪贴板](https://github.com/tmux/tmux/wiki/Clipboard)。

## 验收

任务列出的七条验收命令最终均退出 0。五条 Cargo 命令均使用任务指定的 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`。

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-tui -- --check` | 0 | 通过 |
| `cargo check -p kiana-tui --no-default-features` | 0 | 0 错误、0 警告 |
| `cargo check -p kiana-tui --target x86_64-pc-windows-msvc` | 0 | 0 错误、0 警告 |
| `cargo clippy -p kiana-tui --all-targets -- -D warnings` | 0 | 通过 |
| `cargo nextest run -p kiana-tui --test-threads 4` | 0 | 63 个测试二进制，1,510 项通过，6 项跳过，运行 ID `69650d27-e6af-4883-a51c-81fc412d9063` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 整仓 ratchet 和 serde 检查均通过 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 新增违规 0 项 |

回归用例覆盖跨软折行 URL、彩色片段和装饰列选区、三态剪贴板结果、tmux 传递方式、中文硬件光标、无色输出、静态加载器、传统输入序列、无括号多行粘贴、18–60 列表格及 1–17 行输入区。另以 `TERM=xterm-256color COLORTERM=truecolor` 跑过 2 个选区用例，均通过。

## 宿主接线与实机覆盖

- `KIANA_REDUCED_MOTION` 和本次增加的 `KIANA_NOTIFICATIONS` 均未在 `crates/kiana-config/src/settings/env_registry.rs` 登记，需要主控在 Gate 同步登记。
- `kiana-interactive` 当前从 `kiana-config` 取得硬件光标布尔值并把它作为显式参数传入。配置缺省仍返回 `false`，因此主程序的新用户默认值还需要配置层调整，或者在未配置时让宿主采用 TUI 缺省值。
- `kiana-interactive` 的选区复制回调仍通过 `kiana-core` 将原生成功和 OSC 52 回退都映射为旧的 `CopySelectionResult::Ok`，会绕过库的默认复制路径。主程序需要采用这次的默认策略或透传 `ClipboardOutcome`，才能对该回调内的 OSC 52 显示未确认状态。
- 实机矩阵覆盖范围仍待验证，包括 Apple Terminal、iTerm2、Kitty、Ghostty/VTE、Linux Wayland/X11、Windows Terminal/WSL，以及 SSH/tmux 和 IDE 分屏。本轮通过终端替身和字节断言验证行为，Windows 运行行为仍需实机确认。
- 本轮写入范围为 `crates/kiana-tui/**` 和本报告，未写入 Cargo 清单、锁文件、其他 crate 或 Git 状态。
