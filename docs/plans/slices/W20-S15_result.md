# W20-S15 结果报告

`kiana-durable` 的三项 Stage 0 整改通过验收。全量测试 920 项通过、10 项跳过，crate 内 ratchet、serde 和严格 CPO 违规均为 0。原始审计与 Master PRD §15.4 使用同一编号。切片任务 §2 对调了 `PM-DUR-04` 与 `PM-DUR-06`。

| 原始审计 / PRD 编号 | W20-S15 任务编号 | 实现与验证 |
| --- | --- | --- |
| `PM-DUR-04` | `PM-DUR-06` | 清理 JS/TS 风格报错。registry 缺内建任务、调度器停泊与阶段错误、Bash 超时、inbox 数据校验、Memory/SQLite 扫描与历史读取均提供 Rust 语境下的原因及处理指引。补齐了两处接手时仍缺少的诊断。排队写入的 `EntryDraft` 无效时显示提交 ID 和撤回后重提的办法。阶段未取得持久进展时显示任务 ID、阶段和提交进度的办法，缺失阶段显示 `<missing>`。两处均补充回归断言。 |
| `PM-DUR-05` | `PM-DUR-05` | `create_read_tool` 默认 `ReplayPolicy::Safe`，`tool_search` 继续显式声明 `Safe`。`write`、`edit`、`bash`、PowerShell 延用 `Unsafe` 默认值。该 crate 的内建注册中没有 `glob`、`grep`、`ls` 或 `find`。恢复要求落盘策略与当前注册策略同时为 `Safe`，已有 `Unsafe` checkpoint 继续按保守策略处理。回归测试从 `Execute` checkpoint 驱动真实 `read` 注册和本地文件读取，并验证四种有副作用的工具即使遇到落盘 `Safe` 也会结算为中断。 |
| `PM-DUR-06` | `PM-DUR-04` | `JsonlStorageOptions::default()` 开启 `fsync`，显式 `JsonlStorageOptions { fsync: false }` 仍可用于压测和临时模式。存储模块文档说明了默认值、显式关闭方式和后端选型。回归测试逐项比对两种选项的文件操作，验证默认先刷 sidecar，再发布并刷写 `main.jsonl`，也覆盖 sidecar 回收、仅主日志写入和终态提交。 |

编号依据见[原始 crate 审计](../../../reports/crate-pm-audit/kiana-durable.md)、[Master PRD §15.3–15.4](../../specs/KIANA_MASTER_PRD_v2.md)与[切片任务](W20-S15_task.md)。

## 接手范围

按文件展开的初始状态包含 76 个已修改的跟踪文件、4 个删除的跟踪文件和 71 个未跟踪文件。除了任务提及的在途变更，工作树还包含 scheduler、session、types 和 storage conformance 拆分及存储持久化改动。对照了三项 Quick-Win 的现有实现、回归用例和静态检查结果，在现有实现上补齐诊断及回归验证。

本次源文件改动限于 `src/harness/inbox.rs`、`src/harness/scheduler/phase.rs`、`src/harness/context.rs` 和 `src/session/session/` 下的 `lifecycle.rs`、`line.rs`、`storage.rs`。测试改动限于 `tests/harness_inbox.rs`、`tests/harness_tasks.rs`、`tests/harness_tools_recovery.rs`、`tests/harness_runtime/mod.rs` 和 `tests/codemode.rs`，以上路径均在 `crates/kiana-durable/`。仓库根 `Cargo.toml`、`Cargo.lock` 及 crate `Cargo.toml` 的哈希与接手时一致。其他 crate 的并行工作可见于工作树的独立变化，命令记录仅包含只读 Git 操作。

全量测试还发现两处 CodeMode 夹具与现有依赖行为的偏差，以及会话关闭时的分页竞态。CodeMode 发现用例改为校验可选参数声明，批量日志用例为自己的沙箱设置 50 个并发调用的容量，保留原有的批量提交断言及生产默认值。会话线上已接纳的上下文读取可完成首个离线页。关闭启动后，离线扫描会拒绝续页，后端等待已接纳的读取退出后关闭。

## 验收

验收命令均使用 `CARGO_TARGET_DIR=/data/cargo-target` 与 `CARGO_BUILD_JOBS=2`。Cargo 命令另设 `CARGO_INCREMENTAL=1` 与 `RUSTC_WRAPPER=`。

| 命令 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `cargo fmt -p kiana-durable -- --check` | 0 | 通过。 |
| `cargo clippy -p kiana-durable --all-targets -- -D warnings` | 0 | 全部目标通过。 |
| `cargo nextest run -p kiana-durable --test-threads 4` | 0 | 920 项通过，0 项失败，10 项跳过。 |
| `cargo nextest run -p kiana-durable --test harness_lifecycle --test harness_storage_failure --test-threads 4` | 0 | 31 项通过，覆盖关闭封印前已接纳的读取和关闭后的续页拒绝。 |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 0 | 最后一次全仓运行的 ratchet 和 serde 均通过。按 crate 核查的 152 个源文件均无 ratchet 或 serde 违规。 |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 全仓无新增违规。`kiana-durable` 的 10 个基线命中已清零，inbox 1 项、Memory 4 项、SQLite 5 项。 |
| `python3 scripts/check_cpo_redlines.py --check --strict --json` | 1 | 额外的全仓严格检查。按 `crates/kiana-durable/` 前缀筛选为 0 项，定向断言通过。全仓另有 101 项既有命中。 |

定向运行的四个回归用例全部通过，覆盖[无效排队写入](../../../crates/kiana-durable/tests/harness_inbox.rs)、[没有持久进展的任务阶段](../../../crates/kiana-durable/tests/harness_tasks.rs)、[内建工具恢复](../../../crates/kiana-durable/tests/harness_tools_recovery.rs)与 [JSONL 默认刷盘和显式关闭](../../../crates/kiana-durable/tests/jsonl_storage.rs)。[关闭时已排队的读取](../../../crates/kiana-durable/tests/harness_lifecycle.rs)和[关闭时拒绝续页](../../../crates/kiana-durable/tests/harness_storage_failure.rs)各独立复跑 10 次，全部通过。
