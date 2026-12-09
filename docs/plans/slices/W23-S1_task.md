# Slice `W23-S1`: `kiana-codemode` Stage 2 全量闭环（Cranelift Wasm 磁盘缓存 <50ms、静态意图扫描与流式调用钩子、>32 队列限流、首尾截断保 `store()` 与 0 CPO 红线 · `CM-01/02/03/08/09/10`）

## 1. 严格边界与禁令
- **唯一可修改路径**：`crates/kiana-codemode/**` 与结果报告 `docs/plans/slices/W23-S1_result.md`。
- **绝对禁止修改**：任何 `Cargo.toml`、`Cargo.lock` 或其他 crate 文件；禁止任何 `git` 写操作；禁止在生产/wire 路径使用 `serde_json::to_string`（统一 `kiana-json`）。
- **权威参考**：完整阅读 `reports/crate-pm-audit/kiana-codemode.md`、`docs/adr/ADR-W10.md` 与 `docs/specs/KIANA_MASTER_PRD_v2.md` §7.1 & §15.4 `kiana-codemode` 行。

## 2. 核心整改清单（`CM-01/02/03/08/09/10` 全清 + 清零 `kiana-codemode` 全部 CPO 静态红线，直击 `PTC-01` 门禁！）
1. **`CM-01` [Must-Have] 本机 Cranelift Wasm 编译产物磁盘缓存（命中 < 50ms）与冷编译隔离**：
   - 使用 `wasmtime::Module::serialize()` + `Module::deserialize_file()`（或等价本机缓存机制，按引擎版本 + target + CPU features + 字节码 SHA-256 指纹 keyed、原子落盘写临时文件再 `rename`，损坏缓存自动回退重编）实现磁盘缓存，确保二次/热启动加载命中 **< 50ms**；
   - 将 Wasm 引擎冷编译耗时严格排除出脚本 `timeout_ms` 倒计时（在引擎准备完毕开始执行用户脚本时才启动脚本超时时钟），并透出可选预热进度事件/回调供 UI 呈现“首次编译沙箱内核中…”。
2. **`CM-02` [Must-Have] 执行前静态工具意图扫描与执行中流式调用钩子**：
   - 实现静态脚本工具调用扫描器（提取脚本中引用/调用的工具列表，在运行前返回声明意图供审批/UI 预览）；
   - 提供运行期流式事件回调（`on_tool_call_start` / `on_tool_call_finish` / `on_console_output`），让终端与桌面端实时看到沙箱内正在执行的工具进度，终结黑盒感。
3. **`CM-03` [Must-Have] 超过 32 并发工具调用改为内部队列限流而非硬熔断杀脚本**：
   - 将原超过 32 个并发 `Promise.all`/`Promise.allSettled` 工具调用直接硬熔断杀死脚本的行为，改为有界内部并发信号量/排队调度（默认并发窗口 32，超出排队等待而非爆死），同时保留总调用数上限与超时硬帽防滥用！
4. **`CM-08/09/10` [Should/Nice-to-Have] 输出首尾截断保 `store()`、大 Schema 摘要与 CJK 工具名消歧、受控 `sleep` 退避**：
   - 输出超限时默认采用首尾截断（Head+Tail）并完整保留 `store()` 持久状态与清晰截断提示，绝不炸毁脚本丢状态；
   - 修复大 Schema 悬崖式退化为 `args: unknown`（优先保留顶层必填/高频字段摘要）与 CJK/连字符工具名规范化冲突（显式消歧不静默吞工具）；
   - 为受控批量任务提供有界 `sleep(ms)`（严受剩余预算与取消信号约束）；
   - 清零 `crates/kiana-codemode/src/**` 全部 CPO 静态红线命中（`runtime/vm/session.rs` 剩余 1 处，目标 **0**！）。

## 3. 验收命令（全部必须退出 0）
```bash
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo fmt -p kiana-codemode -- --check
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo clippy -p kiana-codemode --all-targets -- -D warnings
CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4 cargo nextest run -p kiana-codemode --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_cpo_redlines.py --check
```
并在报告中实测记录二次加载 Cranelift 磁盘缓存的实际耗时（ms）与 `crates/kiana-codemode/` 剩余 CPO 红线违规数（目标 0）。
