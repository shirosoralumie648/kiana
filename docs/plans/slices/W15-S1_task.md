# Slice W15-S1: `kiana-ai` — 清零 2 项 P0 (`KAI-01/02`) + 共享 HTTP Client/凭据缓存 (`KAI-06`) + `crush` `CacheWarmer` + `forgecode` `SortTools`/`ReasoningNormalizer` + **AKV (`2610.28577`)**

## 背景与范围
- 负责 crate：`crates/kiana-ai`（**严禁修改任何其他 crate、根 `Cargo.toml` 或 `Cargo.lock`**；保持 100% 满足 `check_wasm_portability.py --strict-all` 0 blockers！）。
- **绝对禁止**任何 git 写操作（禁止 `git commit`/`checkout`/`reset`/`stash`/`clean`）。
- **权威输入**：实施前必先完整阅读 `reports/crate-gap-audit/kiana-ai.md` 与 `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（§7 `crush`、§8 `forgecode`、§2.2 论文 `2610.28577` AKV）。
- **建筑约束**：新文件 ≤ 600 生产行，新函数 ≤ 120 行，老文件不超出 `.config/arch-ratchet.json` 基线；严禁使用 `serde_json::to_string`。

## 必须完成的任务
1. **`KAI-01` [P0 · KV-Cache 与 Anthropic 400 止血]：确立单一 `cache_control` 断点真相源**
   - 核查 `src/request_policy/cache.rs` 与 `src/api/{anthropic_messages.rs, openai_completions.rs, bedrock_converse_stream/}`：
   - 禁止 `request_policy` 经 `on_payload` 对已经协议化的 payload 做二次盲注覆盖 `CacheRetention::Long`（1h TTL）或突破 Anthropic 4 断点上限导致 5 断点 400 硬错！
   - 新增多轮工具调用 Anthropic payload 回归测试，断言总 `cache_control` 断点数严格 `<= 4` 且 1h `ttl: "1h"` 绝不被降级覆写！
2. **`KAI-02` [P0 · 解阻 Windows 编译]：消除无平台守卫的 Unix `libc` FFI 与 `sh -c`**
   - 检查 `crates/kiana-ai/src/` 全部 `libc::`、`std::os::unix` 及 `sh -c` 引用（含 `callback_server.rs`、`openai_chatgpt.rs`、`model_catalog.rs` 等）：
   - 凡标准库/Tokio 可跨平台替代的（`tokio::net::lookup_host`、`io::ErrorKind::AddrInUse`/`AddrNotAvailable`/`FilesystemLoop`）全部替换为跨平台标准实现；确实为 Unix 专属的用 `#[cfg(unix)]` 与 `#[cfg(not(unix))]` 守卫隔离，确保非 Unix / Windows 目标零未定义符号！
3. **`KAI-03`/`05`/`06` [P1]：全局共享 HTTP Client + 凭据缓存 + Codex/Bedrock/Google 重试修复**
   - 在 `src/http/reqwest_client.rs` 提供全局共享 `default_reqwest_client() -> Arc<ReqwestHttpClient>`（`OnceLock` 单例），替换 6 个适配器每请求重复新建 `ReqwestHttpClient::new()` 的冷握手损耗；提供通用 `ExpiringTokenCache<K, V>`；
   - 修复 `openai_codex_responses.rs`：`decode_base64_atob` 支持 `URL_SAFE_NO_PAD` 兼容回退，停止对 400/401/403/404/422 无意义重试，SSE 解析支持 `\r\n\r\n`；
   - 修复 `bedrock_converse_stream/retry.rs` `sleep_bedrock_retry` 经 `tokio::select!` 响应 `CancellationToken` 并尊重 `max_retries`；修复 `google_shared.rs` 尊重 `Retry-After` 与瞬断重试。
4. **`crush` `CacheWarmer` + `forgecode` `SortTools`/`ReasoningNormalizer` + 论文 `2610.28577` AKV `CacheOpLog`（新增轻量模块 `src/cache_engineering.rs` ≤ 320 行）**：
   - `sort_tools_deterministically`（确定性工具字典序排列保障 KV-Cache 前缀字节稳定）与 `normalize_reasoning_for_model_switch`（跨模型切换清洗失效思维链签名）；
   - `CacheWarmerPolicy`（对齐 `crush`：`max_output_tokens = 16`、`max_per_run = 3`、Extended Thinking `5×` 盈亏平衡判定 `should_warm_with_thinking`）；
   - `AkvCacheOpLog { drop: BTreeMap<usize, Vec<usize>>, reposition: Vec<usize> }`（对齐 `2610.28577`，纯数据可选序列化经 `kiana_json`）。

## 统一增量编译环境变量与验收命令（必须全部执行并记录真实输出）
```bash
export CARGO_INCREMENTAL=1
export RUSTC_WRAPPER=
export CARGO_TARGET_DIR=/data/cargo-target
export CARGO_BUILD_JOBS=4

cargo fmt -p kiana-ai -- --check
cargo check -p kiana-ai --all-targets
cargo clippy -p kiana-ai --lib --bins --no-deps -- -D warnings
cargo nextest run -p kiana-ai --lib --test-threads 4
python3 scripts/check_architecture.py --check-ratchet --check-serde
python3 scripts/check_wasm_portability.py --strict-all
```

完成后将详细的中文结果报告写入 `docs/plans/slices/W15-S1_result.md`。
