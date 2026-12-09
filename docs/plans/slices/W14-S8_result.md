# W14-S8 验收结果

2026-12-03（北京时间）。实现范围为 `crates/kiana-tui`。本切片依据 `docs/plans/slices/W14-S8_task.md` 和 `reports/crate-gap-audit/kiana-tui.md` 核对六项整改。

## 实现与验证覆盖

| 编号 | 实现与覆盖 |
| --- | --- |
| TUI-001 | 主屏全量和差分渲染都按终端显示列裁切超宽非图像行，并在末尾复位 SGR。内部饱和计数累计被裁切的行，详细转储可查看计数。零尺寸跳过绘制，缩窗后的光标列限于视口。重绘日志和详细转储采用尽力写入，详细转储在同步输出帧结束后写入配置目录或系统临时目录。Linux PTY 子进程验证 TUI panic 的恢复序列和原有 `termios` 在前一个 panic hook 输出诊断前已恢复。备用屏在组件挂载遍历后进入，在最终文档渲染前退出。 [主屏渲染](../../../crates/kiana-tui/src/main_screen.rs) · [终端会话与 PTY 测试](../../../crates/kiana-tui/src/terminal/session_mode.rs) |
| TUI-002 | 核对 Prep 已启用 `default = ["native"]`，聚合既有 `x11`、`darwin`、`win32`，各依赖由 Cargo 目标条件隔离。Darwin、Win32 共用 Worker 和 Linux X11 Worker 将平台调用的 panic 收尾为 `Unavailable`，并释放当前作业槽位。修饰键查询 panic 时按未按下处理。回归覆盖有等待者和等待者提前丢弃后重新提交作业。 [平台特性](../../../crates/kiana-tui/Cargo.toml) · [共用 Worker](../../../crates/kiana-tui/src/native/mod.rs) · [X11 Worker](../../../crates/kiana-tui/src/native/linux_x11.rs) |
| TUI-003 | `BoundedTerminalWriter` 在追加时累计 UTF-16 码元，只扫描新输入。分块沿 Unicode 标量边界并复用输出缓冲。主屏差分直接借用新旧行进行比较。回归覆盖代理对跨块边界，以及全量、差分和缩窗裁切。 [渲染器](../../../crates/kiana-tui/src/main_screen.rs) · [渲染回归](../../../crates/kiana-tui/tests/tui_render.rs) |
| TUI-004 | Windows 进入 raw 输入前先为标准输出启用 `ENABLE_PROCESSED_OUTPUT` 和 `ENABLE_VIRTUAL_TERMINAL_PROCESSING`。保存 stdin/stdout 的原句柄及 `DWORD` 模式，正常停止、退出恢复或销毁会话时按快照还原。备用屏在会话启停边界之外写控制序列时，临时启用并回收 VT 输出模式。 [Win32 控制台](../../../crates/kiana-tui/src/terminal/win32_console.rs) · [终端驱动](../../../crates/kiana-tui/src/terminal.rs) |
| TUI-005 | `AccessibilityCapabilities` 与 `ColorPolicy` 识别四个环境偏好。非空 `NO_COLOR` 禁用着色，`FORCE_COLOR` 优先，值 `0` 或 `false` 也禁用着色。主屏和备用屏共用着色过滤，保留反显、粗体和链接。`REDUCE_MOTION` 让 `Loader` 保持静态，`KIANA_ACCESSIBLE` 同时开启减弱动效并优先使用硬件光标。 [偏好探测](../../../crates/kiana-tui/src/accessibility.rs) · [共享渲染](../../../crates/kiana-tui/src/tui/render.rs) · [加载组件](../../../crates/kiana-tui/src/components/loader.rs) |
| TUI-006 | 编辑器上下移动按终端显示列对齐，在目标行定位到完整字素的 UTF-16 边界，跨 CJK 宽字、软换行和粘贴标记时延续粘性列。CSI-u 接受可选 `;text` 码点列表，按独立事件字段区分按下、重复和释放。零修饰符和数值溢出被拒绝。回归覆盖关联文本从分片 `StdinBuffer` 进入编辑器及单行输入框。 [垂直导航](../../../crates/kiana-tui/src/components/editor/navigation.rs) · [按键解码](../../../crates/kiana-tui/src/keys.rs) · [输入回归](../../../crates/kiana-tui/tests/editor.rs) |

TUI 自有 panic 的回退恢复限定在持有真实终端的线程，并保留此前的 panic hook。宿主组件内部产生的 panic 仍走宿主的异常处理。Windows/macOS 的本次验证以 Linux 上的目标编译为限。Windows ConPTY、桌面剪贴板和真实 IME 交互未实测。Kitty 关联文本覆盖收到 `;text` 后的输入路径，沿用既有握手标志。

## 指定命令与实测输出

使用 `rustc 1.99.1`、`cargo-nextest 0.9.151`。验收使用任务指定的环境变量。

```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4
```

| 验收命令 | 退出码 | 最终输出摘录 |
| --- | ---: | --- |
| `cargo fmt -p kiana-tui -- --check` | 0 | 无输出 |
| `cargo check -p kiana-tui --all-targets` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 45.76s`` |
| `cargo clippy -p kiana-tui --lib --bins --no-deps -- -D warnings` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 5.75s`` |
| `cargo nextest run -p kiana-tui --test-threads 4` | 0 | `Starting 1469 tests across 63 binaries (6 tests skipped)` · `Summary [  32.994s] 1469 tests run: 1469 passed, 6 skipped` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | `Architecture checks: PASS (2/2)` |

最终全量 nextest 运行 ID 为 `dfe40690-352b-431a-9c1a-4deec75820ad`。首轮全量运行在当前环境的 `NO_COLOR=1` 下有三条备用屏搜索用例失败。更新断言后，有色场景检查原有 SGR 序列，无色场景检查颜色序列被移除、搜索导航和反显仍有效。Windows 交叉检查首轮遇到三条 Unix 符号链接测试直接引用 `std::os::unix`，已用 `#[cfg(unix)]` 标记这些用例。

```text
[PASS] ratchet (scanned_files=1882, baseline_entries=509, data_table_exempt_files=0, data_table_prod_lines=0)
[PASS] serde (scanned_files=1882)
Architecture checks: PASS (2/2)
```

使用同一脚本仅扫描 `crates/kiana-tui/src` 的 102 个 Rust 文件，结果为 `ratchet_errors=0`、`serde_errors=0`。脚本计数下，新文件 `accessibility.rs`、`session_mode.rs`、`win32_console.rs` 分别为 116、191、78 生产行。`git diff --check -- crates/kiana-tui` 通过。`kiana-tui` 范围内搜索 `serde_json::to_string` 无命中。三份 Cargo 文件的 SHA-256 与开工前一致。本次写入限于 `crates/kiana-tui` 和本报告，未执行 Git 写操作。

## 补充验收

| 命令 | 退出码 | 最终输出摘录 |
| --- | ---: | --- |
| `cargo check -p kiana-tui --all-targets --no-default-features` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 1m 22s`` |
| `env FORCE_COLOR=1 cargo nextest run --locked -p kiana-tui --test tui_alt_screen --test-threads 4` | 0 | `Summary [   0.639s] 93 tests run: 93 passed, 0 skipped` |
| `cargo check --locked --offline -p kiana-tui --all-targets --target x86_64-pc-windows-msvc` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.36s`` |
| `cargo check --locked --offline -p kiana-tui --all-targets --no-default-features --target x86_64-pc-windows-msvc` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.47s`` |
| `cargo check --locked --offline -p kiana-tui --all-targets --target x86_64-apple-darwin` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.49s`` |
| `cargo check --locked --offline -p kiana-tui --all-targets --no-default-features --target x86_64-apple-darwin` | 0 | ``Finished `dev` profile [unoptimized + debuginfo] target(s) in 12.61s`` |

各目标执行 `cargo tree --locked --offline -p kiana-tui -e normal --depth 1 --target <目标>`，并以 `--no-default-features` 复查，六条命令均退出 0。Linux 的默认直接依赖包含 `x11rb v0.14.0`，macOS 包含 `objc2 v0.6.5`、`objc2-app-kit v0.3.2`、`objc2-foundation v0.3.2`，Windows 包含 `windows-sys v0.61.2`。关闭默认特性后三个目标的 `kiana-tui` 直接依赖均不含各自原生后端。

完整控制台日志保存在 `/tmp/kiana-w14-s8-acceptance.2yM1wm/`。
