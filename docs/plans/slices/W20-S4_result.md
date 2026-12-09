# W20-S4 执行结果

2026-12-03，依据任务单、`kiana-tui` 产品审计和主 PRD §15.4 对应条目，在 `kiana-tui` 完成 Stage 0 整改。

## 实现与回归覆盖

| 整改项 | 实现与测试 |
| --- | --- |
| `TUI-PM-03` 主屏宽度与粘贴恢复 | 主屏在全量和差分输出前按终端显示列裁切超宽文本，保留完整字素并闭合样式和 OSC 8 链接。每个主屏渲染器首次裁切时记录 JSONL 告警，包含时间、首个超宽行号、原始最大宽度、视口宽度和裁切行数。日志只记录布局元数据，写入失败时渲染继续。测试覆盖中文宽字符、缩窗和裁切后继续接收键盘输入。括号粘贴空闲 2 秒后自动交付已接收文本，也可连续按两次 `Ctrl+C` 提前恢复。每次最多保留 1 MiB，按 UTF-8 边界裁切，超量数据会继续作为粘贴数据消耗。主屏和备用屏都将粘贴期限纳入终端轮询调度。测试覆盖丢尾符、空闲唤醒、分片尾符、迟到尾符、超限、取消和恢复后的按键。 |
| `TUI-PM-05` 占位符、空态与鼠标 | 不带后缀的折叠粘贴标记重编号后保持 `[paste #1]`。`SelectList` 默认显示中性空态，调用方仍可自定义文案，列表空态按实际宽度截断。`Input` 点击位置使用提示符的显示宽度和水平滚动偏移，备用屏搜索框将文本区内的鼠标事件转发给输入框。测试覆盖空提示符、单列提示符、带 ANSI 样式的中文提示符和滚动后的点击。 |
| `TUI-PM-06` 快捷键提示与告警 | `CancellableLoader` 默认显示 `(Esc to cancel)`，改绑后显示当前取消键。搜索动作解绑后仍可点击导航箭头。TUI 键位管理器输出 `tui.keybindings.unknown_action` 和 `tui.keybindings.invalid_key` 结构化告警，未知动作有近似拼写时附带建议。有效按键保留，全部无效的配置回退到默认键，显式空数组仍表示解绑。 |
| `TUI-PM-07` 表格和模糊搜索 | Markdown 的右对齐与居中应用于表头和每个换行后的数据单元格，补白以显示列宽计算。`SelectList` 与 `SettingsList` 共用模糊匹配评分和稳定排序。`SelectList` 同时匹配显示标签和条目值。测试断言 CJK 表格列位置、样式和换行结果，并比较同一查询在两种列表中的顺序。 |

TUI 诊断文件名为 `kiana-tui-diagnostics.jsonl`，默认位于系统临时目录的 `tui` 子目录。主屏支持沿用调用方指定的日志目录。应用层 `kiana-config` 的 `keybindings.json` 加载器会在调用 TUI 管理器前过滤部分非法按键值。这些项会在上游被丢弃，TUI 的告警覆盖送达管理器的配置项。 [应用层过滤入口](../../../crates/kiana-config/src/keybindings/mod.rs)

## 验收记录

| 验收命令 | 最终退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-tui -- --check` | `0` | 格式通过 |
| `cargo check -p kiana-tui --no-default-features` | `0` | 零错误、零警告 |
| `cargo check -p kiana-tui --target x86_64-pc-windows-msvc` | `0` | 交叉检查零错误、零警告，未运行 Windows 真机测试 |
| `cargo clippy -p kiana-tui --all-targets -- -D warnings` | `0` | 严格 Clippy 通过 |
| `cargo nextest run -p kiana-tui --test-threads 4` | `0` | 1,489 项通过，0 项失败，6 项既有手工演示或基准按默认配置跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `0` | 扫描 2,122 个文件，ratchet 和 Serde 均通过 |

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-tui -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --no-default-features
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-tui --target x86_64-pc-windows-msvc
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-tui --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-tui --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
```

严格 Clippy 复跑前去掉了既有粘贴测试中两处多余的克隆。扩展 TUI 的单线程测试仅在该测试函数上标记了 `Arc` 检查预期，保留 `ExtensionTui::update` 要求的 `Arc` 接口。独立构建目录的集中回归另外通过 827 项。

本次仓库内写入仅涉及 `crates/kiana-tui/**` 和本报告。仓库根目录及 `kiana-tui` 的 `Cargo.toml`、根 `Cargo.lock` 的 SHA-256 与任务开始时一致。Git 只用于读取和核对变更。
