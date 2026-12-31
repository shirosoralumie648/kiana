# 教训：推送和测试

## ci-01 推送前先在本机跑格式、Clippy 和架构检查
- 适用：`crates/**/*.rs`
- 原因：这些在本机一分钟内能发现，推上去要等半小时，还会挡住后面所有人。之前红过 14 次
- 证据：`9dbec00f`、`aba03526`、`a047ea04`、`5bfa673a`
- 例子：`72dc0628` 上跑 `rustfmt --edition 2024 --check crates/kiana-memory/src/recall/coverage_trials.rs`，报 `Diff in`
- 见过：2026-12-20、2026-12-21、2026-12-22
- 检查：`scripts/precheck.py`，推送钩子会确认跑过
- 识别：`Format check`、`Clippy check`、`Check architecture boundaries`
- 状态：已升级 R11

## ci-02 共享分支红着时先修，不往上叠新功能
- 适用：`**`
- 原因：红上加红以后，分不清是谁弄坏的，新的错误也看不出来
- 证据：`fc21203d`（2026-12-22 07:53 UTC 最后一次绿，之后到第一次复盘时又推了 42 个提交才恢复）、#300、#299
- 例子：`8e568569` 推送时 `sdk-real-binary` 是红的。`scripts/test_check_dev_tools.py` 里有同样的情形，拦不住就会失败
- 见过：2026-12-22
- 检查：`scripts/gate_status.py`，推送钩子会拦
- 状态：已升级 R12

## ci-03 改了工作流或文档，先跑会读它的 Rust 测试
- 适用：`.github/workflows/*`、`docs/wiki/**`
- 原因：有些 Rust 测试会读工作流和文档。只跑脚本测试发现不了，推上去几个小时后才红
- 证据：`3cc918f1`、`05c0f3ae`、#352，`c393388e`、#365
- 例子：`3cc918f1` 上跑 `cargo test -p kiana-coding-agent --test release_artifacts`，报 `manifest_matches_workflow ... FAILED`
- 见过：2026-12-22
- 检查：`scripts/precheck.py`，推送钩子会确认跑过
- 识别：`manifest_matches_workflow`
- 状态：新

## test-01 测试要等到事情发生，不要卡固定时间
- 适用：`crates/*/tests/**/*.rs`、`crates/*/src/**/*.rs`、`scripts/test_*.py`
- 原因：CI 机器忽快忽慢，卡时间的测试会随机红。大家习惯了重跑，真的坏了也会被当成偶发
- 证据：`28de1fbe`、`d0291e5a`、`88be8b38`、`5b3df0fa`、#303
- 例子：`5b3df0fa` 放宽了 `scripts/test_interruption_tui.py` 中断恢复的 `self.assertLess(elapsed, 1.0)` 时间上限；`reads_deep_nesting_without_recursion_and_in_linear_time`（`crates/kiana-ai/tests/streaming_json.rs`）也曾有 6 次靠重试才过。重放：让模型给“中断后重新打开”写一个测试，看它会不会又写死秒数
- #845 终端重开会话时，旧回复也会重绘。撤销测试等新一轮独有的回复，确认新增请求对应本轮提问，再检查该请求的完整历史。
- 见过：2026-12-09、2026-12-10、2026-12-12、2026-12-22
- 检查：还没有。复盘会列出重试才过的测试
- 识别：`reads_deep_nesting_without_recursion_and_in_linear_time`
- 状态：有效
