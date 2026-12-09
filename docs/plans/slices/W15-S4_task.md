# Slice W15-S4: `kiana-agent-core` — 清零 2 项 P0 (`DEF-001/002`) + KV-Cache 止损 (`DEF-003`) + LoopGuard/Budget/Steering (`DEF-004~006`) + **L1 编辑后轻提醒 (`2610.34577`)**

## 背景与范围
- 负责 crate：`crates/kiana-agent-core`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 满足 `check_wasm_portability.py --strict-all` 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-agent-core.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§2.8 论文 `2610.34577` L1 轻提醒）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`DEF-001` [P0]：收口 `LoopGuard` 硬停事件生命周期契约（消除漏 `TurnEnd` 与双发 `AgentEnd`）**
   - 将 `LoopGuard` 硬停收口为与预算 cap 同构的正常终态（经 `finish_turn` 发 `TurnEnd` → 单次 `AgentEnd`，保留末轮真实 token/费用账单与 Span 闭合）；严禁 `run_loop` 在返回 `Err` 时重复发送 `AgentEnd`，在 `Agent::execute_run` 增加单次 `emitted_agent_end` 守卫！
2. **`DEF-002` [P0]：参数感知 `Shared/Exclusive` 工具并发读写屏障 + 并发上限 + Panic 隔离**
   - 在工具调度元数据增加 `ConcurrencySafety::{Shared, Exclusive}`（默认 fail-closed `Exclusive`；支持按参数动态判定，读类工具标 `Shared`）；
   - 实现读写屏障调度器：连续 `Shared` 工具受控并发执行（含最大并发限流与 `catch_unwind` 隔离），遇 `Exclusive` 工具排空在途 `Shared` 后独占串行执行，避免默认全并行致 `edit`/`bash` 竞态，也避免单个顺序工具拖累整批全串行退化！（保持既有公开字段与测试向后兼容。）
3. **`DEF-003` [P1 · KV-Cache 核心止血]：瞬态提醒迁离 `Message::System`**
   - 严禁将预算提醒、LoopGuard 提醒、Final Turn 指令写入第 0 条 `Message::System` 历史！改为仅存在于当次请求的 ephemeral 尾部 `UserMessage`（带 `<system-reminder>` 元标记），彻底保持 `SystemMessage` 前缀跨轮字节一致且绝不污染 `Agent::reset()`！
4. **`DEF-004`/`005`/`006` [P1] + 论文 `2610.34577` L1 编辑后轻提醒**：
   - `loop_guard.rs`：`ReadFileLoop` 将分页区间 `(offset, limit, start_line, end_line)` 纳入进展判定（推进式分页读不误杀！），修复 `detect_long_cycle` 多字节 UTF-8 字符边界对齐（不再跳过中文循环！）与多工具批次结果回溯索引；
   - `budget.rs`：运行中以 `remaining_wall_clock()` 派生截止定时器抢占超时流/工具（准确归类 `TimeCapped`），新增 `on_model_changed(&mut self, model: &Model)`；
   - `agent_loop.rs`：流式 `response.recv().await` 包裹 `tokio::select!` 抢占响应 `CancellationToken`，工具批次之间轮询 Steering；
   - 新增可配置的 **L1 编辑后轻量验证提醒**（连续写/改工具后在当次 ephemeral 尾部注入精简验证检查提示，不修改 System Prompt 前缀、不启用 L2 拒绝完成循环）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-agent-core -- --check
cargo check -p kiana-agent-core --all-targets
cargo clippy -p kiana-agent-core --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-agent-core --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S4_result.md`。
