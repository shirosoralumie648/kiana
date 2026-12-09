# W20-S8 结果报告

## 实施结果

| 条目 | 实施结果 |
| --- | --- |
| CM-04 运行诊断 | 超时、中断预算耗尽、内存上限和微任务失败均提供卡点、进度与改写建议。超时列出最早的三项等待调用的工具名称、序号和等待时长，并标注剩余数量。处理工具回复时发生 OOM 或微任务异常，会标出对应回复的工具与序号，以及当时仍在等待的调用。进度按已答复和已开始的宿主调用数记录。OOM 显示生效的内存限额，微任务失败保留原始异常。 |
| CM-05 提示与 Rust 文案 | prelude 的工具拼写提示指向实际存在的 `ALL_TOOLS`。Wasm 路径、Worker 入口及缺少回调的错误改用 Rust API 对应的文案。确定性运行声明工具或全局函数时，在启动前检查 `CodemodeRunOptions::on_call`。 |
| CM-06 源码与结果兜底 | 源解析器和沙箱入口可剥离 `js`、`ts` 和无标签的完整外层围栏，保留正文行号。输出和返回值将 `Set` 转为元素数组，将 `Map` 转为 `[键, 值]` 数组，以保留 JSON 可表示的键类型与迭代顺序。检测到未等待的 Promise 时提示添加 `await`。每次运行最多记录 10 条未处理拒绝的控制台警告，同一微任务检查点前补上拒绝处理器即可抑制警告。 |
| CM-07 Rust 配置与 TypeScript 声明 | Worker、Inline 和 Remote 沙箱均公开 `with_tool_call_limits`。`render_declarations_with_builtins` 和 `BUILTIN_GLOBALS_DECLARATIONS` 提供内建全局的类型声明。封闭的空对象输入渲染为 `()`，接受空对象且仍可接收参数的输入渲染为 `args?`。 |

## 已知边界

- 含顶层 `await` 的脚本仍使用 QuickJS 的原生异步执行。例如 `await 0; return Promise.resolve(42)` 会得到 `42`。QuickJS 在结果进入序列化前已接管该 Promise，这一路径没有单独的漏 `await` 诊断。同步脚本直接返回 pending 或 fulfilled Promise、序列化嵌套 Promise，以及异步脚本等待无法完成的 Promise，均有诊断覆盖。
- prelude 更新后，确定性运行的沙箱指纹随之改变。`kiana-durable` 会按现有指纹校验拒绝在新版本上恢复仍记录旧指纹的运行。
- `kiana-builtin-extensions` 的精确文案快照仍含 `echo(args: …)` 旧签名。新签名会影响该快照。该文件位于本切片路径之外，本轮未运行下游测试。

## 指定验收

| 命令 | 退出码 | 结果 |
| --- | --- | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-codemode -- --check` | 0 | 通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-codemode --all-targets -- -D warnings` | 0 | 通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-codemode --test-threads 4` | 0 | 369 项通过，0 项跳过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | serde 通过。ratchet 扫描 2,174 个文件，发现 17 条超限，涉及 `kiana-ai`、`kiana-env`、`kiana-sandbox` 和 `kiana-tui`。 |

测试覆盖三种沙箱后端的超时和并发 OOM 定位、微任务原始异常、缺少 `searchTools` 的提示、三种围栏与行号、集合序列化、Promise 拒绝与后续捕获、`exit()` 和输出超限被捕获后的终止行为、空参数签名和调用限额。

用同一架构脚本单独核对 `kiana-codemode` 的 41 个生产 Rust 文件，ratchet 与 serde 均通过。全仓命令最后一次复验中的超限文件如下，数值为实际值 / 上限。

| 文件 | 超限项 |
| --- | --- |
| `crates/kiana-ai/src/api/kiana_messages.rs` | 生产行数 1747 / 1746，最长函数 294 / 293 |
| `crates/kiana-env/src/bash_registry.rs` | 最长函数 123 / 120 |
| `crates/kiana-sandbox/src/execution_policy.rs` | 生产行数 684 / 677，最长函数 70 / 67 |
| `crates/kiana-sandbox/src/lib.rs` | 最长函数 82 / 79 |
| `crates/kiana-sandbox/src/violation.rs` | 内联测试行数 258 / 150 |
| `crates/kiana-tui/src/colors.rs` | 生产行数 736 / 722 |
| `crates/kiana-tui/src/components/editor/mod.rs` | 内联测试行数 496 / 494 |
| `crates/kiana-tui/src/components/editor/render.rs` | 生产行数 513 / 502 |
| `crates/kiana-tui/src/components/loader.rs` | 生产行数 521 / 518，内联测试行数 231 / 211 |
| `crates/kiana-tui/src/components/markdown/mod.rs` | 生产行数 922 / 917，最长函数 199 / 198 |
| `crates/kiana-tui/src/keybindings.rs` | 最长函数 202 / 201 |
| `crates/kiana-tui/src/terminal_colors.rs` | 生产行数 668 / 663 |
| `crates/kiana-tui/src/text.rs` | 生产行数 3661 / 3630 |

写入范围为 `crates/kiana-codemode/**` 和本报告。已核对工作区 `Cargo.toml`、`Cargo.lock` 和本 crate 的 `Cargo.toml` 与任务开始时的内容一致。未执行 Git 写操作。
