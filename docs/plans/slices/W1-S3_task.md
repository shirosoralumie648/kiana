# W1-S3 任务书：PM v2 · M0 Anthropic 前缀缓存断点核验与多轮稳定性加固

## 目标
落地 `docs/plans/design/work-design/01-ALWAYS-ON-PM-CLM-ARCHITECTURE.md` §4 & §5 中 `kiana-ai` 侧的 **M0 前缀缓存稳定性要求**：
1. 全面审计 `crates/kiana-ai/src/api/anthropic_messages.rs` 中所有放置 `cache_control` 断点的位置（`system`、`tools`、`messages`）以及现有缓存相关测试；
2. 核验并加固多轮对话下的 `cache_control` 断点放置策略：
   - 严格保证单次请求总 `cache_control` 断点数 **≤ 4**（Anthropic API 硬上限）；
   - 确保当多轮对话（例如包含工具调用/工具结果的连续多轮 turn）追加新一轮 `user` / `tool_result` 消息时，在剩余断点预算允许的情况下，不破坏既有单轮/短对话测试，同时最大化多轮历史前缀的 KV Cache 命中稳定度（例如：若当前 `system` + `tools` + 末尾 `user` 共用 ≤ 3 个断点且历史消息足够长，评估是否在倒数第二条稳定 `user` 消息放置滚动前锚点以防止单断点移动导致旧前缀错失，**或者**若既有黄金测试严格约束某场景只放 1 个 message 断点，则精确界定触发条件与不变量并补齐完整回归测试！）；
3. 新增针对多轮对话前缀缓存稳定性的确定性回归测试（覆盖：单轮、多轮追加 tool_result、带/不带 system 与 tools 时的总断点数 ≤ 4 不变量、5m/1h retention 传播、以及追加新消息后已有稳定前缀字节完全一致）。

## 独占文件所有权（严禁修改此列表之外的任何文件！）
- EDIT `crates/kiana-ai/src/api/anthropic_messages.rs`
- NEW/EDIT `crates/kiana-ai/tests/` 中与本任务直接相关的测试文件（优先新建 `crates/kiana-ai/tests/anthropic_prefix_cache_breakpoints.rs`，不破坏任何既有测试！）
- NEW `docs/plans/slices/W1-S3_result.md`

## 硬约束
- **git 只读**：严禁运行 `git commit`、`git add`、`git checkout`、`git reset`、`git stash`、`git clean`。
- **严禁触碰 `crates/kiana-ai/src/api/anthropic_messages.rs` 以外的已有生产文件**（注意 `bedrock_converse_stream.rs`、`event_stream.rs`、`model_catalog.rs` 等在工作树有已有改动，严禁触碰！）与 `Cargo.toml`/`Cargo.lock`。
- **禁止运行 `cargo fmt` 修改文件**，只允许 `cargo fmt --check`，手写对齐格式。
- **统一增量编译环境**（与其他 5 路 Rust worker 共享热缓存，严禁改用 `CARGO_INCREMENTAL=0`）：
  ```bash
  export CARGO_INCREMENTAL=1
  export RUSTC_WRAPPER=
  export CARGO_TARGET_DIR=/data/cargo-target
  export CARGO_BUILD_JOBS=4
  ```
- 新增函数必须 ≤ 120 行，注释用简体中文，错误文案用英文。

## 现状事实（已核对，先通读上下文再动手）
- `crates/kiana-ai/src/api/anthropic_messages.rs:3373-3416`：当前 `convert_messages` 仅给 `params.last_mut()`（当 role 为 `user` 或 `system`）的最后一个可缓存块挂 `cache_control`。
- 先搜索全文件 `rg -n "cache_control" crates/kiana-ai/src/api/anthropic_messages.rs` 与 `crates/kiana-ai/tests/`，理清：
  1. `system` 块占用几个 `cache_control`（0 或 1，注意 `system` 可能有多个块或 Claude Code billing header）；
  2. `tools` 块占用几个 `cache_control`（0 或 1，以及是否放在最后一个 tool 上）；
  3. `messages` 块目前占用几个 `cache_control`；
  4. 现有 `anthropic_*` 与 `cache_retention` 测试是否断言了精确的 `cache_control` 个数和位置！
- **设计原则（零回归优先）**：
  - 先跑一遍既有 Anthropic 相关测试，确认全部基线全绿；
  - 若引入多轮双锚点（倒数第二个可缓存 `user` 消息 + 最后一条可缓存 `user`/`system` 消息），务必通过明确的剩余预算计算：`remaining = 4usize.saturating_sub(used_in_system_and_tools)`，且仅在 `remaining >= 2` 且存在至少 2 条独立 `user` 轮次（如多轮 tool-use 循环）时放置前锚点——并且必须先检查全部现有 `kiana-ai` 测试是否受影响（如有任何黄金断言只期望末尾 1 个断点，必须核实该测试意图：若旧测试正是验证“短对话 2 条消息”，则设定合理的多轮门槛或在有明确依据的前提下说明并保持零回归！）；
  - 抽取一个小的纯辅助函数（≤ 60 行）负责在消息数组中放置带上限预算的 `cache_control` 断点，使逻辑清晰、可单测、满足新函数 ≤ 120 行红线。

## 验证命令（必须逐条执行并贴原始输出到 `docs/plans/slices/W1-S3_result.md`）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt --check -p kiana-ai
cargo check -p kiana-ai --all-targets
cargo nextest run -p kiana-ai --test anthropic_prefix_cache_breakpoints --test-threads 4
cargo nextest run -p kiana-ai --test cache_retention --test api_anthropic_codex_payloads --test anthropic_cache_write_1h_cost --test anthropic_sse_parsing --test-threads 4
cargo nextest run -p kiana-ai -E 'binary(/anthropic/)' --test-threads 4
git diff --stat -- crates/kiana-ai/
```
（注：如个别 e2e 用例因沙箱无法绑定 localhost socket 报 EPERM，照实列出用例名与原始报错并标注「沙箱 socket 受限」，主控将在本机复跑；其它失败必须修。）

完成后将中文结果报告（含所有 `cache_control` 放置点审计表、策略设计理由、测试输出）写入 `docs/plans/slices/W1-S3_result.md`。
