# Kiana Phase III 全仓差距整改与 2026 前沿平台化施工总计划（Wave 14–19）

> **编制时间**：2026-12-02  
> **权威依据**：
> - `reports/crate-gap-audit/00-summary.md`（37 crates / 342 项缺陷：P0 = 82，P1 = 167，P2 = 76，P3 = 17）
> - `reports/crate-gap-audit/01-frontier-papers-and-new-repos.md`（8 个新参考仓库 + 10 篇 2026 顶会论文）
> - `reports/crate-gap-audit/_audit_index.json` + 37 份独立 Crate 源码对标报告
> - 已获确认放开 `Cargo.toml` / `Cargo.lock` 纳入本次排期
> **执行铁律**：
> - **集中锁文件**：由主控在 Prep Step 一次性完成根 `Cargo.toml` 与各目标 crate 的依赖固定及宿主机 `cargo fetch`；后续并行 Codex 切片（`gpt-6.2-sol`，`model_reasoning_effort=ultra`，最高 8 并发 0 边 DAG）严禁再改 `Cargo.toml` / `Cargo.lock`，确保零锁争抢、零离线沙箱断网失败。
> - **零 git 写操作**：严禁任何 `git commit`/`checkout`/`reset`/`stash`/`clean`。
> - **反孤岛与门禁红线**：全仓保持 7/7 WASM 严格可移植（7 个 portable crate 绝不引入原生/C 依赖）、全仓 37/37 crate `cargo clippy --workspace --lib --bins -- -D warnings` 零警告、`check_architecture.py` 5/5 全绿（新文件 ≤600 生产行、单函数 ≤120 行、0 `serde_json::to_string`）。
> - **每片必独立审计 + 宿主机真进程/真 TCP 复跑**。

---

## 一、Prep Step：集中依赖固定与宿主机离线预拉取（唯一写 `Cargo.lock` 阶段）

| 依赖 | 固定版本 | 目标 Crate | 对应审计缺陷 / 2026 前沿能力 |
|---|---|---|---|
| `ed25519-dalek` | `=3.0.0` (`features = ["std", "zeroize"]`) | `kiana-desktop-core`, `kiana-permissions`, `kiana-session` | `DC-01` Ed25519 自更新验签；`2603.20953` OAP 签名 `PermissionDecision` 与 `ToolReceipt` |
| `seccompiler` | `=0.5.0` (仅 `target_os = "linux"`) | `kiana-sandbox` | `SANDBOX-02` Linux `seccomp-bpf` 纵深防御（不破坏 Windows MSVC 交叉检查） |
| `cedar-policy` | `=4.15.0`（配套 `semver = "=1.0.28"`） | `kiana-permissions` | `cedar` PARC 声明式策略 + `2609.37196` ToolFence 参数溯源/预算账本 |
| `agent-client-protocol` & `agent-client-protocol-schema` | `=5.6.1` / `=1.22.0` | `kiana-rpc-print`, `kiana-host` | 标准 ACP v1/v2 JSON-RPC 2.0 生态互通（Zed/JetBrains/Conductor） |
| `tree-sitter` + `tree-sitter-{rust,typescript,python}` | `=0.26.13` / `=0.24.2` / `=0.23.2` / `=0.25.0` | `kiana-tools` | `2604.10235` CodeComp AST + LSP 代码结构感知截断与 Span 保护（不污染 `kiana-compaction` WASM 环） |
| `syntect` | `=5.3.0` (`default-features = false, features = ["default-fancy"]`) | `kiana-core` | `CORE-006` 纯 Rust `fancy-regex` 替换 6,304 行残缺 highlight.js |
| `schemars` | `=1.2.3` (`features = ["derive", "preserve_order"]`) | `kiana-headless-protocol` | `HP-01~06` 版本化强类型协议与 JSON Schema 导出 |
| `windows-sys` 追加 `Win32_Security_Credentials` | 复用现有 `=0.61.2` | `kiana-config`, `kiana-sandbox`, `kiana-host` | `CFG-03` Windows 凭据管理器、`SANDBOX-06` Windows Restricted Token、`KIANA-HOST-001` Windows 宿主 |
| `wasmtime`（已固定 `=50.0.0`） | 复用现有 pin，避免 `extism` 拉入重复 `wasmtime 49` | `kiana-extensions` | 按 `extism` 架构落地多语言 WASM `Manifest` + `CompiledPlugin` + `Send+Sync` `Pool` + `CancelHandle` |

---

## 二、数学 0 边 DAG 波次总览（Wave 14 → Wave 19，覆盖全部 37 Crate 与 82 项 P0）

| 波次 | 并发切片（0 边反链，动态补位最高 8 并发） | 覆盖 Crate 与核心缺陷 / 2026 论文落地 |
|---|---|---|
| **Wave 14A (L0 · 3 并发)** | `W14-S1` `kiana-json`, `W14-S2` `kiana-sandbox`, `W14-S3` `kiana-env` | `KJ-01/02/05/06` 流式解析/64位整数/Canonical JSON；`SANDBOX-01/02/03/06` 凭证屏蔽/Linux seccomp-bpf/WSL2/管道 relay/Windows Phase1/`microsandbox` `DestinationGroup` IMDS 阻断；`ENV-001/002/003` 写线程保护/`waitid`/JobObject/`SWE-ReX` `BashSession` REPL |
| **Wave 14B (L1 · 7 并发)** | `W14-S4` `kiana-telemetry`, `W14-S5` `kiana-codemode`, `W14-S6` `kiana-mcp`, `W14-S7` `kiana-memory`, `W14-S8` `kiana-tui`, `W14-S9` `kiana-lsp`, `W14-S10` `kiana-headless-protocol` | `TEL-001/002` OTLP Histogram 3 处 tag + `privacy_pipelines` 接线；`CODEMODE-01/02/03/05` 除 300s/OOM 静默/`$ref` panic/`spawn_blocking`；`MCP-001/002/003/004` 关停死锁/有界读/OAuth HTTPS；`MEM-001/003/004/005` CJK 召回修复 + **Momento (`2606.00832`)** 易变性锚点 `[STALE]`；`TUI-001/002/004` 除 panic/激活 native/ConPTY；`LSP-001~007` 升级原生 `Send+Sync` + 诊断与自动发现；`HP-01~06` 有界行读 + `schemars` Schema 导出 |
| **Wave 15 (L2–L4 · 动态 3→2→2 并发)** | `W15-S1` `kiana-ai`, `W15-S2` `kiana-chord`, `W15-S3` `kiana-sdk` → `W15-S4` `kiana-agent-core`, `W15-S5` `kiana-durable` → `W15-S6` `kiana-core`, `W15-S7` `kiana-env-client` | `KAI-01/02/06` 单一 `cache_control`/Windows 编译/共享 HTTP Client + `crush` `CacheWarmer` + `forgecode` `SortTools`/`ReasoningNormalizer` + **AKV (`2610.28577`)** `CacheOpLog`；`CHORD-001/002/003` SQLite 后台池/`$ref` 环/`AbortSignal`；`SDK-001/002` panic 隔离/ADR-018；`DEF-001~006` `LoopGuard` 账单/`Shared-Exclusive` 并发屏障/ephemeral 提醒 + **L1 编辑后轻提醒 (`2610.34577`)**；`DUR-001/002` 日志压缩 + `File::try_lock()`；`CORE-001/002/004/006` TLS 接线/`dup2` fd 级 `output_guard`/统一锁/`syntect` 换 hljs；`ENV-CLI-002/003` 沙箱透传/破环防泄漏 + `SWE-ReX` `Deployment` trait |
| **Wave 16 (L5–L8 · 动态 2→3→4 并发)** | `W16-S1` `kiana-permissions`, `W16-S2` `kiana-session-core` → `W16-S3` `kiana-compaction`, `W16-S4` `kiana-config`, `W16-S5` `kiana-hooks` → `W16-S6` `kiana-desktop-core`, `W16-S7` `kiana-theme`, `W16-S8` `kiana-ext-api`, `W16-S9` `kiana-ui-kit` | `PERM-001/002/003` POSIX/PowerShell 绕过 + ADR-005 地板 + **`cedar-policy`** + **ToolFence (`2609.37196`)** + **OAP (`2603.20953`)** `AgentPassport`/Ed25519；`SC-01/02/03/04` 发包 400/`parentId` 环/写锁/`perfect-caching` 指标；`CMP-01~04` 接线 `ptl.rs` + **CliffCompaction (`2609.26779`)** + 思维链签名迁移；`CFG-01~05` `!command`/MDM Fail-Closed/Win+macOS 钥匙串/`File::try_lock()`/`CacheWarmer`；`HOOK-001/002` `TrustHasher` + OAP `Enforcing` Fail-Closed；`DC-01/02` **Ed25519 自更新验签** + `HostLink` 修复；`THEME-001/002` 防穿越 + `pump()`；`EXTAPI-001/002` 能力清单 + fail-closed UI；`UIKIT-001/002` OSC 8 清洗 + Diff 熔断 |
| **Wave 17 (L9–L11 · 动态 2→1→2 并发)** | `W17-S1` `kiana-export`, `W17-S2` `kiana-tools` → `W17-S3` `kiana-extensions` → `W17-S4` `kiana-builtin-extensions`, `W17-S5` `kiana-resources` | `EXP-001/002` `<style>` XSS/CSP/脱敏；`TOOLS-001~004` 子代理读状态隔离/`multi_edit` 原子写/`ShellSnapshot` 沙箱/去 OS 线程 LSP 桥 + **CodeComp (`2604.10235`)** `tree-sitter` AST 结构截断；`EXT-01~04` 能力清单沙箱/泵与事务重载/看门狗/Drop 修复 + **Extism 范式 `WasmPluginHost` (`wasmtime 50`)**；`builtin-extensions::EXT-01/02/06` Codemode 预算封顶/MCP 防注入与稳定排序；`RES-01/02/03/06` 供应链/`@import`/软链环/System Prompt 动静态边界 |
| **Wave 18 (L12–L14 · 1→2→1)** | `W18-S1` `kiana-session` → `W18-S2` `kiana-interactive`, `W18-S3` `kiana-rpc-print` → `W18-S4` `kiana-coding-agent` | `KS-01/02/04/05` `BRIDGE_LOCAL` 死锁/Windows 锁/子代理压缩续聊 + **L3 只读沙箱并行 Critic (`2610.34577`)** + **`ClaimRecord` 冲突聚合 (`2611.22245`)** + OAP Ed25519 `ToolReceipt`；`KIA-INT-001/002/003` 去 `process::exit`/Windows 编译/消灭 100Hz 忙轮询；`RPC-PRINT-001~004` `--serve`/WP21 v3 事件流/HTTP Daemon 鉴权 CORS UDS + **ACP v1/v2 适配层**；`CA-01/02/06` Cron 沙箱/`--ephemeral` 零泄漏/冷启动加速 + ACP/远控入口 |
| **Wave 19 (L15 + Desktop Tauri · 3 并发 + Grand Gate III)** | `W19-S1` `kiana-evals`, `W19-S2` `kiana-host`, `W19-S3` `desktop/src-tauri/` + `desktop/ui/` → **Grand Gate III** | `EVAL-001/002` 解锁真实 Rust 评测驱动 + **CI 红队 (`2605.17634`)** + **Momento `Pass^k` (`2606.00832`)**；`KIANA-HOST-001/002/003` Windows 宿主/解除强制离线/Fail-Closed Project Trust + ACP 模式；`desktop/src-tauri/` 接线 `sync_status` 与 Ed25519 更新校验；最终 **Grand Gate III**（37/37 Clippy 0、全目标检查、Windows MSVC、5/5 架构、7/7 WASM、全部安全红队与真 TCP E2E） |

---

## 三、每波门禁与审计铁律

1. **切片自检**：所有切片必跑 `cargo fmt -p <crate> -- --check`、`cargo check -p <crate> --all-targets`、`cargo clippy -p <crate> --lib --bins --no-deps -- -D warnings`、`cargo nextest run -p <crate>` 与 `python3 scripts/check_architecture.py --check-ratchet --check-serde`。
2. **主控独立审计**：每切片完成后主控必读核心改动源码与红队测试，确认无假实现、无绕过、无 `serde_json::to_string`、无超线违规，并在宿主机复跑所有被沙箱拦截的 socket/TCP/Landlock/seccomp 测试。
3. **磁盘与基线**：每波门禁清理 `/data/cargo-target/debug/incremental`（>15m）与 `/tmp/kiana-*`，刷新 `--init-ratchet`。

---

## 四、Phase III 执行总账（Wave 14–19 全部 38/38 切片 + Grand Gate III 全绿收口 · 2026-12-03）

全部 **38 / 38 切片**均按 0 边 DAG 并发完成、逐片独立审核并在宿主机复跑所有受沙箱限制的实网 TCP / UDS / Landlock / seccomp / ulimit 用例；根 `Cargo.lock` SHA-256 自 Prep Step 起全程零漂移（`e4fd9de15c134793f66b32369359a698e5a43b1f5aa2987b85a5dc965ff29a21`）。

| 波次 | 完成切片 | 核心实证结果（均含宿主机实跑与跨 crate 联调修复） |
|---|---|---|
| **Prep** | 集中依赖钉死 | 固定 `ed25519-dalek = "=3.0.0"`、`seccompiler = "=0.5.0"`、`cedar-policy = "=4.15.0"`、`agent-client-protocol = "=5.6.1"` / `schema = "=1.22.0"`、`tree-sitter = "=0.26.13"` + 3 语法、`syntect = "=5.3.0"`、`schemars = "=1.2.3"`、`wasmtime = "=50.0.0"` |
| **Wave 14** | 10/10 (`W14-S1..S10`) | `kiana-json` 109/109、`kiana-sandbox` 123/123（seccomp + IMDS）、`kiana-env` 211/211（`ulimit -n 8192` + `BashSession`）、`kiana-telemetry` 207/207（14 TCP）、`kiana-codemode` 353/353、`kiana-mcp` 460/460（60 TCP + 修复 `streams.rs:280`）、`kiana-memory` 123/123（CJK BM25 + Momento `[STALE]`）、`kiana-tui` 1,469/1,469、`kiana-lsp` 32/32 + 真实 `rust-analyzer` E2E、`kiana-headless-protocol` 30/30（Draft 2020-12 Schema） |
| **Wave 15** | 7/7 (`W15-S1..S7`) | `kiana-ai` 581+ 全量 TCP（`SortTools`/`ReasoningNormalizer`/`CacheWarmer`/AKV）、`kiana-chord` 248 + 282 `sqlite-node`、`kiana-sdk` 44/44 + 真 CLI E2E 4/4、`kiana-agent-core` 278/278（27 TCP + `Shared/Exclusive` + L1 轻提醒）、`kiana-durable` 190 + 66 WAL、`kiana-core` 268/268（`syntax_highlight.rs` 6,304L→538L `syntect`）、`kiana-env-client` 146/146（`Deployment`） |
| **Wave 16** | 9/9 (`W16-S1..S9`) | `kiana-permissions` 299/299（Cedar + ToolFence + OAP Ed25519）、`kiana-session-core` 379/379 + 并发压测 10/10、`kiana-compaction` 200/200（`CliffCompaction`）、`kiana-config` 1,068/1,068（22 TCP + `env_registry` 全绿）、`kiana-hooks` 142/142（11 Wiremock + OAP Fail-Closed）、`kiana-desktop-core` 51/51（Ed25519 验签）、`kiana-theme` 119/119（WCAG 4.5:1 + TOCTOU 安全）、`kiana-ext-api` 97/97、`kiana-ui-kit` 102/102（100KiB Diff ~25ms） |
| **Wave 17** | 5/5 (`W17-S1..S5`) | `kiana-export` 103/103 + JSDOM、`kiana-tools` 602/602（CodeComp `tree-sitter` AST + 原子写 + 读作用域隔离）、`kiana-extensions` 899/899（10 TCP + `WasmPluginHost` on `wasmtime 50`）、`kiana-builtin-extensions` 363/363（30 TCP + Codemode/MCP 封顶/排序/CJK）、`kiana-resources` 620/620（2 TCP + 供应链/软链/`DYNAMIC_BOUNDARY`） |
| **Wave 18** | 4/4 (`W18-S1..S4`) | `kiana-session` 1,579/1,579（`BRIDGE_LOCAL` + `File::try_lock()` + L3 Critic + `ClaimRecord` + Ed25519 `ToolReceipt`）、`kiana-interactive` 1,267/1,267（零 `process::exit` + 真 PTY 无锁恢复 + 零 100Hz 空转 + `easter-egg`）、`kiana-rpc-print` 326/326（Linux UDS `0600` 10/10 + `mesh_live_e2e` 4/4 + ACP v1/v2）、`kiana-coding-agent` 953/953（Cron 沙箱/`--ephemeral` 封堵/冷启快路径 + 宿主机全套 TCP 与 20 项跨波次集成修复） |
| **Wave 19** | 3/3 (`W19-S1..S3`) | `kiana-evals` 254/254（16 TCP + `credential-broker` 2/2 + CI Red-Team 8/8 + Momento 9/9 + `Pass^k`）、`kiana-host` 33/33（解除强制离线/禁扩展 + Fail-Closed Trust + 补齐 `ensure_extension_runtime()` + 真实二进制 ACP 流式模型回合 `stopReason=end_turn` PASS）、`desktop/src-tauri/` + `desktop/ui/`（21 Rust + 55 UI + Vite 构建 + 补齐 `HelloResponse.workspace_trusted` 握手透传 + 隔离门禁 PASS） |
| **Grand Gate III** | 100% PASS | **37/37 Crate `cargo clippy --workspace --lib --bins -- -D warnings` 退出 `0`**；`cargo check --workspace --all-targets` & `easter-egg` 全绿；Windows MSVC 6 纯 Rust Crate 交叉检查退出 `0`；`check_architecture.py` **5/5 PASS**（2,090 文件）；`check_wasm_portability.py --strict-all` **7/7 PASS**；`check_desktop_isolation.py` + `check_i18n_catalog.py` + Python 脚本 **72/72 PASS**；`env_registry` 7/7 + 跨端终验 789/789 PASS |

> **后续衔接**：已根据 [KIANA_MASTER_PRD_v2.md](../../specs/KIANA_MASTER_PRD_v2.md)（v2.2，37 Crates × 389 项 PM 体验评审 + 云主 PM / EasyTier P2P / Kiana Hub）制定下一阶段总排期，见 [2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md](./2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md)（Phase IV Waves 20–27）。
