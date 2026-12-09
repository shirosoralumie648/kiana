# W22-S3 执行结果

2026-12-03，依据任务单、`kiana-lsp` 产品审计及主 PRD §6.5、§15.4，完成本切片的 `kiana-lsp` 实现与 crate 内验收。全仓架构检查仍有范围外失败。 [W22-S3 任务单](W22-S3_task.md)

## 实现与回归覆盖

| 整改项 | 实现与测试 |
| --- | --- |
| `GAP-01` 多语言与本地发现 | 内置语言服务器预设增至 21 个，覆盖 `clangd`、`jdtls`、`ruby-lsp`、`solargraph`、`csharp-ls`、`omnisharp`、`zls`、`lua-language-server` 等，按本机可执行文件发现。Unix 可优先搜索最近子项目及工作区的 `.venv/bin`、`venv/bin`、`node_modules/.bin` 等受控目录，接受指向工作区内的 npm 链接，拒绝越界链接和世界可写的工作区路径组件。惰性发现的命令在实际启动前重新校验。Linux 沙箱回归覆盖系统所有者映射、重启时变更安装权限及备用环境回退。 |
| `GAP-02` 编辑与诊断 | 增加 `notify_file_change`、`wait_for_diagnostics_stable` 和 `notify_file_saved_and_diagnose`，同步 `didChange`、`didSave`、`didCreateFiles`、`didDeleteFiles` 以及服务器适用的文件监听通知。相对监听规则以服务器所属子项目为基准。Push 和 Pull 均可回传结构化诊断，包含严重度、零基 UTF-16 范围、规则码、消息及关联位置。覆盖静默窗口、当前版本、Pull 增量复用、超时、取消，以及空报告和未收到报告的区别。 |
| `GAP-03` 重构与修复 | 提供 `prepare_rename`、`rename`、`code_actions`、`resolve_code_action` 与 `type_definition`。`WorkspaceEditPlan` 支持 `changes` 和 `documentChanges` 的 `TextDocumentEdit`，可预览新旧文本。应用时复核工作区边界、文档版本、文件身份与内容，先暂存再逐文件原子替换，失败时按倒序尝试恢复。测试覆盖中文、Emoji、代理项中间偏移、混合换行、重叠范围、路径逃逸、预览后修改、多文件回滚和外部写入冲突。 |
| `GAP-04` 启动和索引进度 | 处理 `window/workDoneProgress/create` 与 `$/progress`，在 `ServerStatus` 中提供启动、索引、退避和失败状态，以及服务器上报的标题、消息和百分比。`-32801`、`-32802` 等瞬态错误在原请求时限内按 500 ms、1 s、2 s 退避。启动与普通请求默认均为 30 s，可分别配置。协议测试验证冷启动进度、重试请求 ID 与进度结束。 |
| `GAP-08` 冷却恢复与重载 | 失败冷却默认 30 s，后续请求可重新启动。`restart_server` 按服务器名与子项目路径定位实例，并重开此前跟踪的文档。`reload_workspace` 尝试 rust-analyzer 的原生重载，也支持发送配置刷新。测试覆盖定向重启、冷却恢复和其他实例持续运行。 |
| `GAP-09` 扇出与符号定位 | `clients_for_file` 和 `request_all` 并行访问匹配的已配置与自动发现服务，逐服务返回结果。`workspace_symbols_all` 在配置服务及已知子项目之间查询。`resolve_symbol_position` 支持 `symbol#N`，将指定行上的第 N 个完整匹配转换为 UTF-16 坐标。 |
| `GAP-10` 资源回收 | 每个客户端跟踪至多 64 个打开文档，并向支持关闭通知的服务发送 `didClose`。单连接内的文档版本单调递增，淘汰后重开可识别旧版本 Push。`reap_idle_servers` 按策略回收无借用且无在途请求的进程，默认阈值为 15 分钟，可通过策略禁用。 |

`GAP-05` 的 stderr 尾部与退出码和 `GAP-06` 的错误提示、安装指引在切片开始时已有实现，对照现有回归验证。`GAP-07` 复用了显式环境变量校验、禁用开关和文件名匹配，并补充主流语言 ID 与自定义文件类型校验。

## 交付边界

- PRD §6.5 的应用层默认启用和 `edit`、`write`、`apply_patch` 自动回喂由 `kiana-tools` 接线。本切片交付了可供该层调用的 `kiana-lsp` 接口，应用层行为仍待单独接线验证。
- 没有版本号的 Push 诊断只能依据收到时间和静默窗口判断。文档关闭后，服务端若仍有相同 URI 的无版本报告，协议无法精确关联到打开周期。
- 文档 LRU 维持 64 个的硬上限。大量文档同时发起查询时，被淘汰的文档可能仍有在途请求。服务器级空闲回收会避开在途请求。
- 工作区编辑限于工作区内现有普通文件的文本操作。多文件编辑的发布和回滚分文件执行，发生进程中断或外部并发写入时，部分恢复可能失败，错误会返回冲突信息。
- 真实服务器验收使用 Linux 上的 rust-analyzer。其他预设以可执行文件与协议替身测试覆盖。非 Unix 平台的自动发现使用系统 `PATH`。

## 验收记录

| 任务指定检查 | 退出码 | 结果 |
| --- | --- | --- |
| `cargo fmt -p kiana-lsp -- --check` | `0` | 格式通过 |
| `cargo clippy -p kiana-lsp --all-targets -- -D warnings` | `0` | 严格 Clippy 通过 |
| `cargo nextest run -p kiana-lsp --test-threads 4` | `0` | 73 项通过，0 项失败，1 项指定端到端用例按默认配置跳过 |
| `KIANA_LSP_E2E=1` 的指定 rust-analyzer 用例 | `0` | 1 项通过，真实服务器跳转定义耗时约 10 秒 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | `1` | Serde 通过。Ratchet 报告改动范围外的行数超限 |
| `python3 scripts/check_cpo_redlines.py --check` | `0` | CPO 检查通过，新增红线 0 项 |

```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-lsp -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-lsp --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4
KIANA_LSP_E2E=1 CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-lsp --test-threads 4 --run-ignored only -E 'test(=rust_analyzer_go_to_definition)'
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```

全仓架构检查在任务开始时已报告 `kiana-sdk` 的超限项。后续失败条目随共享工作区变化。最终架构扫描检查了 2,191 个源码文件，ratchet 报告 `kiana-headless-protocol`、`kiana-sandbox` 和 `kiana-tui` 共 13 项生产代码、函数或内联测试行数超限，Serde 通过。使用同一脚本和基线定向检查 `kiana-lsp` 的 30 个源码文件，ratchet 和 Serde 均通过。任务指定的六条命令中五条退出 0，全仓验收条件尚未满足。

本次仓库内写入限于 `crates/kiana-lsp/**` 和本报告。核对了仓库根 `Cargo.toml`、`Cargo.lock` 和 `crates/kiana-lsp/Cargo.toml`，三者的 SHA-256 与执行前一致。Git 仅用于只读核对。生产协议帧沿用 `kiana-json`。
