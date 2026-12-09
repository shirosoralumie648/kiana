# W20-S14 结果报告

`kiana-agent-core` 已完成 PRD Stage 0 Quick-Win 全部 4 项（`PM-06`、`PM-07`、`PM-08`、`PM-09`）实现与收口验收，清零 `crates/kiana-agent-core/` 全部 CPO 静态红线命中（`2 -> 0`，严格模式 0 命中），`crates/kiana-agent-core/src/**` 全部 24 个文件通过 `ratchet` 与 `serde` 检查（0 违规），7/7 WASM 严格可移植环通过，`kiana-agent-core` 全量 288 项 nextest 测试与 2 项 doctest（含 `README.md` Rust 示例）全部通过。

## 1. 核查与实现覆盖（`PM-06` / `PM-07` / `PM-08` / `PM-09`）

| 编号 | 实现与测试覆盖 |
| --- | --- |
| `PM-06` `LoopGuard` Unicode 字符窗口与分因脱困文案 | `src/loop_guard.rs` 引入 `content_char_offsets` 按 Unicode `char`（标量值）维护 8,000 字符历史、64 字符 `ContentChanting` 窗口与 160 字符 `LongCycleRepetition` 周期窗口，彻底消除多字节 UTF-8 截断与中文短语误报；`observe_alternating` 明确点名交替工具；`src/loop_guard/guidance.rs` 为 12 类检测器按“重复工具调用 / 重复文本输出 / 错误死循环”定制 `reminder()` 脱困提醒与 `recovery()` 硬停恢复指引，通过 `LoopDetection::stop_message()` 明确说明对话历史已保留及下一步恢复操作。测试覆盖：`tests/loop_guard.rs`（`repeated_short_chinese_passages_do_not_form_full_character_windows`、`chanting_counts_full_mixed_width_windows_after_history_trim`、`long_cycle_detects_repeated_chinese_at_an_unaligned_byte_offset`、`alternating_calls_warn_after_two_cycles`、`consecutive_tool_calls_warn_at_three_and_stop_at_five`、`invalid_arguments_and_execution_failures_are_separate_detectors`）与 `tests/loop_guard_budget.rs`（工具重复、纯文本重复、执行失败重复 3 类硬停的恢复指引断言）。 |
| `PM-07` 未知工具 `Did you mean?` 纠错建议 | `src/agent_loop/tool_suggestions.rs` 实现 `unknown_tool_message` 并在 `src/agent_loop.rs` 统一接入未知工具路径：工具集为空时明确提示 `No tools are available in this turn.`；存在候选时结合大小写无关精确匹配、前缀匹配、`_` / `__` 尾段动作匹配与 Damerau-Levenshtein 编辑距离（短名 ≤ 1、长名 ≤ 2）给出最多 3 个排序候选（`Tool '<name>' not found. Did you mean: ...?`），避免仅共享 MCP 命名空间或完全无关名称误推荐。测试覆盖：`tests/agent_loop.rs`（`model_tool_calls_receive_ranked_suggestions_for_available_tools` 与 `validates_runs_the_hooks_and_reports_failures_as_error_outcomes`）。 |
| `PM-08` `BudgetWarning` 可读时长、剩余量与一致百分比 | `src/budget/warning.rs` 与 `src/budget.rs` 将墙钟毫秒格式化为人类可读时长（如 `45s`、`2m 15s`、`3m 0s`、`0.999s`）；四类预算（`Turn` / `Token` / `Cost` / `WallClock`）统一展示已用、上限与剩余量；按 `< 75%` 与 `>= 75%` 分级给出收口紧迫度文案；`BudgetWarning.ratio` 改为实际已用比例并与 XML `ratio="..."` 及正文百分比共用 `usage_percent()`（同时兼容历史序列化预警），确保无百分比自相矛盾；单轮跨多档阈值合并发一次高紧迫度警告。测试覆盖：`src/budget/warning.rs` 内联单元测试（4 项）与 `tests/loop_guard_budget.rs`。 |
| `PM-09` 原生 Rust `README.md`、清除 JS/V8 残留与 0 CPO 红线 | `README.md` 重写为原生 Rust Crate 指南，含 workspace 依赖配置、可编译运行的最小 `Agent` 示例（通过 `lib.rs` `#![doc = include_str!("../README.md")]` doctest 实测）以及 `BudgetConfig` / `LoopGuard` / `ContextReport` / `AgentRunCollector` / `SessionTelemetry` / `proxy::stream_proxy` 速查表；清除 `src/stream_fn.rs`（改为 `AgentOptions::stream_fn` / `set_default_stream_fn()`）与 `src/agent.rs`（改为 `follow_up()`）中的 JS 驼峰提示；清除 `src/proxy.rs` 中 2 处 V8 TypeError（204/205 空响应体与 `data: null` / 非法 JSON SSE 事件改为面向排障的原生错误文案），使 `crates/kiana-agent-core/src/proxy.rs` CPO 红线由 `2 -> 0` 清零。测试覆盖：`tests/proxy.rs`、`tests/agent.rs`、`tests/public_api.rs` 与 `src/stream_fn.rs`。 |

## 2. 本次接手收口修复项

1. **清零 `crates/kiana-agent-core/src/proxy.rs` ratchet 违规**：前置改动在 `src/proxy.rs` 第 29 行引入 `#[cfg(test)] mod tests;` 指向 `src/proxy/tests.rs`，导致 `check_architecture.py` 将第 29 行后 1,333 行计为 `inline_test_lines`（超限 `0`）。已将其中 `reports_null_and_malformed_event_payloads` 完整迁入集成测试 `crates/kiana-agent-core/tests/proxy.rs`（通过 `MockServer` + `stream_proxy` 覆盖 `data: null` 与 `data: {broken` 端到端路径），移除 `src/proxy.rs` 内联 `#[cfg(test)] mod tests;` 及空目录 `src/proxy/`。
2. **修复未收尾编译与 `clippy -D warnings` 阻断**：
   - 修复 `tests/agent_loop.rs:760` 中 `TranscriptContext` 字段访问错误（改为 `context.as_context().messages.last()`）。
   - 按 `clippy.toml` 规则替换 `kiana-agent-core` 测试代码中的 `serde_json::to_string`：`src/identity.rs`、`tests/util/calculate.rs`、`tests/util/get_current_time.rs`、`tests/proxy.rs` 统一改为 `kiana_json::stringify`；`tests/public_api.rs`（验证各公开类型 `serde::Serialize` 线格式实现）改为通过 `serde_json::to_vec` 封装的本地辅助函数 `serialize_json`，避免屏蔽自定义 `Serialize` 逻辑同时满足 `clippy::disallowed_methods`。

## 3. 验收命令与实测结果

| 命令 | 退出码 | 实测结果 |
| --- | ---: | --- |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-agent-core -- --check` | 0 | 通过 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-agent-core --all-targets -- -D warnings` | 0 | 全部目标通过，0 警告 |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-agent-core --test-threads 4` | 0 | `288 tests run: 288 passed, 0 skipped` |
| `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo test --doc -p kiana-agent-core` | 0 | 补充验证：2 项 doctest 通过（含 `README.md` 示例与 `src/index.rs` `compile_fail`） |
| `python3 scripts/check_wasm_portability.py --strict-all` | 0 | 7/7 crate 全部 PASS（`kiana-agent-core` `blockers=0`） |
| 定向 `check_architecture.py`（`crates/kiana-agent-core/src/**/*.rs` 的 `ratchet` + `serde`） | 0 | 扫描 24 个源文件，`ratchet_errors=0`，`serde_errors=0` |
| `python3 scripts/check_architecture.py --check-ratchet --check-serde` | 1 | 全仓 `serde` 通过（2,230 文件，0 违规）；`crates/kiana-agent-core/` 0 违规；全仓 10 项 `ratchet` 违规均位于范围外并行切片 crate（`crates/kiana-mcp/src/**` 9 项、`crates/kiana-sdk/src/turn.rs` 1 项） |
| `python3 scripts/check_cpo_redlines.py --check` | 0 | 通过（`scanned=2230, violations=103, new=0`），`crates/kiana-agent-core/src/proxy.rs: 2 -> 0 violations (cleared)` |
| `python3 scripts/check_cpo_redlines.py --strict --json`（按 `crates/kiana-agent-core/` 过滤） | 0 | `crates/kiana-agent-core/` 严格模式命中数 = **0** |

## 4. 边界合规核对

- **修改范围**：本次接手仅修改 `crates/kiana-agent-core/**` 下相关源/测试文件（`src/proxy.rs`、`src/identity.rs`、`tests/proxy.rs`、`tests/agent_loop.rs`、`tests/public_api.rs`、`tests/util/calculate.rs`、`tests/util/get_current_time.rs`，删除 `src/proxy/tests.rs`）与本报告 `docs/plans/slices/W20-S14_result.md`。
- **禁令遵守**：未修改任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件（注：`crates/kiana-agent-core/Cargo.toml` 在接手前已有前置工作区改动，本次保持原样未触碰）；未执行任何 `git` 写操作（仅使用只读 `git status`/`git diff` 核查）；生产/wire 路径未新增任何 `serde_json::to_string`。
