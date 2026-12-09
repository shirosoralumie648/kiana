# W20-S13 结果报告

`kiana-sdk` 已完成 `SDK-PM-04` 至 `SDK-PM-07`。SDK 的 59 项测试全部通过，Windows MSVC 交叉检查及 WASM 严格可移植检查通过。全仓结构验收仍受其他 crate 的行数超限影响，SDK 单独使用同一检查器通过 `ratchet` 和 `serde` 校验。

## 实现与回归验证

| 项目 | 实现与覆盖 |
| --- | --- |
| `SDK-PM-04` 流式文本与一键提示 | 原始事件和类型化事件均可通过 `.text_delta()` 读取顶层 `text_delta` 与嵌套在 `message_update` 中的文本增量。直接使用协议 `StreamEvent` 时导入 `StreamEventExt`。`Query` 实现 `futures::Stream`，并提供 `next_text_delta()` 和 `collect_text()`。`KianaClient::prompt()` 用于单轮调用并负责关闭会话，`KianaSession::prompt()` 可在多轮会话中使用。两者都返回文本、完整协议结果和诊断。最终答复优先采用结果帧的文本，结果帧文本为空时使用本轮增量。测试覆盖两种线格式、混合读取和文本回退。 |
| `SDK-PM-05` 配置与权限回调 | `KianaOptions` 支持链式配置、`Clone` 和脱敏 `Debug`。克隆后的选项共享原有 `Arc` 权限处理器。`PermissionCallback::from_fn()`、`from_async_fn()` 及 `.on_permission_sync()`、`.on_permission()` 接受闭包。导入 `PermissionPromptOutcomeExt` 后可以使用 `allow()`、`deny()` 等快捷构造方法，SDK 自动回填缺省的工具调用 ID。测试覆盖共享回调、脱敏和权限响应编码。 |
| `SDK-PM-06` 显式批准与 stderr | `auto_approve_ask(true)` 映射为 `--yes`，保留拒绝规则和灾难性命令检查。`trust_project(true/false)` 对应 `--approve` 或 `--no-approve`，默认沿用 CLI 信任设置。诊断最多捕获 stderr 末尾 64 KiB 的原始字节。可通过会话诊断读取当前快照，或从 `close_with_diagnostics()` 和一键提示读取关停后快照。测试覆盖正常退出时的迟到告警、尾部截断，以及退出为 0 但缺少协议关停确认时的告警。 |
| `SDK-PM-07` 查询取消与进程回收 | `result_with_timeout()` 超时后返回 `SdkError::Timeout` 并立即请求中断。提前释放 `Query` 也会发送协议 `Interrupt`，下一轮等上一轮的终止结果后再发送。未按时结束的轮次进入进程关停流程。会话释放时先中断活动轮次并请求结束会话。`close()` 的优雅退出和终止等待默认分别为 5 秒、2 秒，可通过 `KianaOptions` 配置，也可用 `close_with_timeouts()` 单次指定。测试覆盖迟到回执、取消后会话复用、仅确认中断但仍不结束的子进程，以及超时关停和进程回收。 |

## 指定验收命令

| 命令 | 退出码 | 结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-sdk -- --check` | 0 | 通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo check -p kiana-sdk --target x86_64-pc-windows-msvc` | 0 | Windows MSVC 目标编译检查通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-sdk --all-targets -- -D warnings` | 0 | 全部目标通过，无警告 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-sdk --test-threads 4` | 0 | 59 项通过，0 项跳过 |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7/7 通过 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 `serde` 通过，`ratchet` 报告范围外文件超限。对本切片的 14 个 SDK 源文件单独运行同一检查器，两项均通过。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 通过，新增违规为 0 |

补充运行 `cargo test -p kiana-sdk --doc`，1 项通过。子进程行为由 Linux 上的 JSONL 测试桩验证。Windows 验收涵盖交叉编译。

全仓 `ratchet` 最近一次复跑于 2026-12-03 13:44（北京时间）完成，扫描了 2,150 个 Rust 源文件，并报告以下超限项。

| 文件 | 实际值与上限 |
| --- | --- |
| `crates/kiana-ai/src/cli.rs` | 最长函数 87 行，上限 85 行 |
| `crates/kiana-env/src/frame.rs` | 生产代码 176 行，上限 168 行 |
| `crates/kiana-env/src/list.rs` | 生产代码 284 行，上限 278 行。最长函数 89 行，上限 84 行 |
| `crates/kiana-env/src/session_loop.rs` | 最长函数 125 行，上限 120 行 |
| `crates/kiana-env/src/watch/mod.rs` | 内联测试 530 行，上限 521 行 |
| `crates/kiana-lsp/src/workspace_edit.rs` | 内联测试 434 行，上限 150 行 |

写入范围为 `crates/kiana-sdk/**` 和本报告。核对了工作区及 SDK 的 `Cargo.toml` 和工作区 `Cargo.lock` 的 SHA-256，均与开始时一致。Git 操作用于只读核对。
