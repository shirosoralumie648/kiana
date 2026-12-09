# Kiana Phase IV 全量产品化与生态跃升施工总计划（Wave 20–27 · 对齐 Master PRD v2.2）

> **编制日期**：2026-12-03  
> **权威依据**：
> 1. [KIANA_MASTER_PRD_v2.md](../../specs/KIANA_MASTER_PRD_v2.md)（v2.2，第 1–15 章：北极星指标、六大画像、11+1 配置治理、7 大产品模块、8 条 CPO 红线、22 项 G0–G5 门禁、14 项强制 ADR、37 Crates × 389 项 PM 体验条目、唯一常驻云主 PM / 四层记忆同步 / EasyTier P2P / 原版 `new-api` 独立计费 / Kiana Hub 应用市场）
> 2. [00-pm-summary.md](../../../reports/crate-pm-audit/00-pm-summary.md) + `_pm_audit_index.json`（389 项：135 Must-Have + 123 Quick-Win + 94 Should-Have + 37 Nice-to-Have，现状均分 5.26/10）
> 3. [2026-12-02-AUDIT-REMEDIATION-PLAN.md](./2026-12-02-AUDIT-REMEDIATION-PLAN.md)（Phase III Waves 14–19 工程缺陷清零线，当前 32/38 已过独立审核，剩余 6 切片收口中）
>
> **执行铁律（与 Phase I–III 完全一致）**：
> - **8 并发数学 0 边反链 + 动态补位**：Rust 切片严格按 37-crate 依赖 DAG 零边反链排期，非 Rust 切片（ADR / CI 守卫 / `desktop/ui` / `cloud` / `web` / 多语言 SDK / Kiana Hub）填满 8 并发槽位，零 Cargo 锁冲突。
> - **集中锁文件**：若某 Wave 确需新增 Rust 依赖，仅由主控在对应 Prep 步一次性固定 `Cargo.toml` + `Cargo.lock` 并在宿主机 `cargo fetch`；并行 Codex worker（`gpt-6.2-sol`, `model_reasoning_effort=ultra`）严禁改写锁文件。
> - **四大结构红线**：不破坏 L0–L15 单向依赖 DAG；不破坏 7/7 WASM 严格可移植环；不凭空新建多余 Rust Crate；生产/wire 路径 0 `serde_json::to_string`（统一 `kiana-json`）；全仓 `cargo clippy --workspace --lib --bins -- -D warnings` 零警告、`check_architecture.py` 5/5 全绿。
> - **每片必独立审核 + 宿主机实跑（含真实 TCP / Landlock / seccomp / 7 类终端矩阵）**；禁止任何 `git` 写操作。

---

## 一、Phase III（Waves 14–19）与 Phase IV（Waves 20–27）精准衔接边界（零重复造轮子）

Phase III 正在彻底清零 `reports/crate-gap-audit/` 的 82 项 P0 工程/安全缺陷与 10 篇 2026 顶会底座；Phase IV 直接站在 Phase III 完工地基上，把 **389 项 PM 体验缺口、三大差异化王牌产品化、Work-Centric 双层验收完整体、唯一云端主 PM + EasyTier P2P + Kiana Hub** 全部闭环至 **G0–G5 100% PASS**。

| 能力领域 | Phase III（Waves 14–19）已筑牢的底层地基 | Phase IV（Waves 20–27）补全的产品化与体验闭环 |
|---|---|---|
| **安全与沙箱** | `kiana-sandbox` `denyRead` 凭证屏蔽 + Linux `seccomp-bpf` + IMDS 阻断；`kiana-permissions` `cedar-policy` + `ToolFence` + OAP Ed25519；`kiana-hooks` OAP `Enforcing` Fail-Closed；`kiana-host` Fail-Closed Project Trust；`kiana-config` MDM/Win+macOS 钥匙串 | 受管域名 **Loopback Proxy**（TLS 透传、防 DNS 外泄、包仓预设）；`classify_denial` 违规归因卡 + 一键提权重试；本地 stdio `mcpSandboxing: true` + `KIANA_MCP_*` 物理隔离；`proceed-in-sandbox` 默认模式 + `auto_review`；五域 `allowlist.json` + 外部 `delegate` + `kiana permissions check` + 消灭「总是允许」死循环与四处盲签；提交前 **Secret Shield** |
| **耐久与会话** | `kiana-durable` & `kiana-session-core` & `kiana-session` Rust 1.97 `File::try_lock()`、原子落盘、WAL 读事务、`compact()`、`process_start_token` | `JsonlStorageOptions` 默认 `fsync: true`、`read` 改 `ReplayPolicy::Safe`；崩溃重启三栏 **恢复预演卡**；`stats`/`prune`/`compact` 治理；跨会话全文检索；修复 `/stats` 分支重复计费与 UTC 错天；保护命名会话 |
| **Work 与编排** | `kiana-session` `BRIDGE_LOCAL` 修复、子代理溢出重试/共享预算/独立读作用域/技能正文注入、L3 只读 Critic、**`ClaimRecord`**、Ed25519 **`ToolReceipt`** | 简单任务隐形托管、`/work create` 自动聚焦、清零 10 个空壳命令；前置 **Confidence Scoping** + `.kiana/specs/<work>/validation-contract.md`（EARS）+ `.kiana/services.yaml`；强制四段回执 + **Lakeview 实时进度流** + 子代理审批冒泡 + `Ctrl+B` 转后台；`Planning Critic` + PBT（`proptest`/`Hypothesis`/`fast-check`）+ 组合版本再验收 + `--parallel N` Test-Time Scaling 剪枝 |
| **上下文与记忆** | `kiana-memory` CJK BM25 + Momento `[STALE]` 锚点 + `sync_engine.rs`；`kiana-compaction` 接线 `ptl.rs` + `CliffCompaction`；`kiana-resources` `DYNAMIC_BOUNDARY`；`kiana-lsp` `Send+Sync` + 推拉诊断 | 单一强制 `ContextCompiler` A→B→A 零泄露 + `ContextRevision`；`/handoff` + 三段式保活压缩 + Plan/Skills 移出 `untrusted` + `Esc+Esc` 四态 Rewind；精准 **CJK Token 估算器**（在线校准 ≤10%）；`kiana-memory` `Balanced` 默认开启 + 28 天衰减 + 写入回执胶囊 + `/memory` 三栏 Tab + `/dream` + `EnvCapabilityCard` + `find_work_by_file`；`.kiana/rules/*.md` 四态触发 + Skill `$name` 替换 + `/skillify`；`kiana-lsp` 默认解除短路发现 + 编辑后诊断自愈 |
| **工具与 PTC** | `kiana-codemode` 预算封顶/并发信号量/`spawn_blocking`；`kiana-tools` 原子写 + CodeComp `tree-sitter` AST 截断；`kiana-builtin-extensions` MCP Unicode 清洗 + 确定性排序 + CJK BM25 | `kiana-codemode` **Cranelift 磁盘缓存（<50ms）**、冷编译不倒扣超时、>32 内部队列限流、弱模型 2 次失败自动降级原子工具、100% 权限/Hook 穿透；`bash` Background Jobs + 交互式 PTY；`read` 破 256KB + 默认行号；`edit` 真实 `replaceAll` + 新版 Diff；`web_fetch` 真实抽取模型；`/schedule` 修复 `grace_minutes` 清零 96.7% Missed |
| **终端、UI 与冷启** | `kiana-tui` 除 panic/ConPTY/无障碍；`kiana-theme` `NO_COLOR`/WCAG AA/`pump()`；`kiana-ui-kit` OSC 8 清洗/Diff 性能；`kiana-interactive` 去 `process::exit`/Win 编译/去 100Hz 空转；`kiana-coding-agent` `--version`/`--help` 快路径 | **零退出首跑向导**（自动探测 Ollama/LM Studio/vLLM + OSC 8 OAuth + 默认 Opt-out 遥测 + `←` 回退）；全仓清零 36 项 TS/Node 残影 & 裸 `eprintln!`；未知 `/` 命令本地拦截；`--flag=value` 全支持；备用屏 `softWrap`/`noSelect` 智能选字 + 诚实剪贴板 + 中文 IME 硬件光标；宽屏 Side-by-Side Diff + CJK 词级分词 + 色盲主题；`Ctrl+P` Prompt Enhancer；`/readiness [--fix]` |
| **ACP、桌面与远端** | `kiana-rpc-print` v3 事件桥接 + HTTP 安全/UDS + **ACP stdio 适配器**；`kiana-host` 去 `KIANA_OFFLINE=1`/`no_extensions` + Win 宿主 + ACP；`desktop/` Ed25519 更新验签 + `sync_status` | **双向 ACP v1/v2 完整体**（v2 `idempotencyKey`/Background Work/单粒度 cancel/Follow `locations` + **ACP Client 纳管外部代理**）；Desktop 多 Worktree Spaces + 三栏指挥台 + **Multi-buffer 逻辑分组 Diff 审查台 + Move Detection + 批量批注 + Toast Undo** + 指数退避 Resync + `sidecar.json`；`kiana ssh` / `kiana docker` / `kiana remote pull --apply` + 断线保活续传；官方 TS/Python SDK + 语义化 CI 退出码 |
| **云主 PM、P2P 与 Kiana Hub** | `kiana-config::cloud_sync`、`kiana-memory::sync_engine`、`kiana-rpc-print::mesh_client`、`kiana-desktop-core::sync_status`、7/7 WASM 严格可移植内核 | **唯一常驻云端主 PM**（Cloudflare Worker + 单容器 Docker/SQLite 双模运行 `wasm32` 核）+ 全端实时同步时间线 + 原版 **`new-api` 单账号独立计费**；**EasyTier（`--no-tun`）用户态 P2P 快车道** + 4 大现实边缘兜底；移动端 `web/` PWA（语音派活/Lakeview/审阅卡/急停）+ `/gateway` 扫码 + 企微/飞书/钉钉长连接；**Kiana Hub 应用市场**（6 类资源 + Workflow Bundles + 三级信任 + `/skillify → kiana publish`） |

---

## 二、全局波次编排图（Wave 20 → Wave 27 · 8 并发动态补位）

```mermaid
flowchart LR
    P3["Phase III 收口\nWave 18-19 + Grand Gate III"]

    subgraph S0["PRD Stage 0 · 止血、红线与 Quick-Win 闪电战"]
        W20["Wave 20 (ADR 14篇 + CI红线守卫 +\nL0-L6 18 切片 · 8并发)"]
        W21["Wave 21 (L7-L15 19 切片 · 8并发)\n残影清零 · 交互止痛 · 高危默认修复"]
        G21["Gate 21: G0全量 + G1核心\n全仓体验分 >= 6.8"]
    end

    subgraph S1["PRD Stage 1 · 编码心流、安全代理与 CJK 闭环"]
        W22["Wave 22 (L0-L14 14 切片 · 8并发)\nLoopback Proxy · proceed-in-sandbox ·\nLSP/PTY/read · /handoff · CJK · 首跑向导"]
        G22["Gate 22: G1 100% + G2a\nUX-01..03 / CJK-01 / CTX-03"]
    end

    subgraph S2["PRD Stage 2 · 三大王牌与开放生态"]
        W23["Wave 23 (L1-L11 12 切片 · 8并发)\nPTC盘缓存 · 4层防毒Memory ·\nHooks 2.0 · MCP/Toolbox · 扩展.d.ts"]
        W24["Wave 24 (L7-L15 + desktop/ 9 切片 · 8并发)\n双向ACP v2 · Desktop三栏 & Multi-buffer ·\n/export --md --redact · /stats"]
        G24["Gate 24: G2b + G3\nPTC-01 / ACP-01 / CTX-01 / DESK-01"]
    end

    subgraph S3["PRD Stage 3 · Work 完整体、云主 PM、P2P 与 Kiana Hub"]
        W25["Wave 25 (L0-L15 + TS/Py SDK 11 切片 · 8并发)\n契约双层验收/PBT · kiana ssh/docker ·\n多语言SDK · OTLP · 科学证伪对照实验"]
        W26["Wave 26 (云主PM + P2P 6 并发切片)\nwasm32云主PM · 单容器自托管 · new-api计费 ·\nEasyTier no-tun P2P · 4大边缘兜底"]
        W27["Wave 27 (移动PWA/IM + Kiana Hub 6 并发切片)\nweb/ PWA · /gateway & IM长连接 ·\nKiana Hub 6类包+Bundles · 389复评"]
        G27["Grand Gate IV: G0-G5 22/22 PASS\nCPO 8红线 + 7类终端冒烟 + 均分 >= 8.2"]
    end

    P3 --> W20 --> W21 --> G21 --> W22 --> G22 --> W23 --> W24 --> G24 --> W25 --> W26 --> W27 --> G27
```

---

## 三、分波次详细切片清单（100% 映射 37 Crates × 389 PM 条目 + PRD v2.2 全章节）

### Wave 20：强制前置 ADR + CPO 红线 CI 守卫 + L0–L6 Quick-Win 与止血闪电战（20 切片，动态 8 并发）

> **0 边 DAG 调度策略**：2 路非 Rust 切片（`W20-A1` 14 篇 ADR + `W20-A2` CI CPO 红线守卫）率先占 2 槽，与 L0（3 片）→ L1（7 片）→ L2（3 片）→ L3（2 片）→ L4（2 片）→ L5–L6（5 片）按依赖释放动态补位至 8 并发。

| 切片 ID | 目标范围 | 核心落地（PRD 条款 + 精确 PM ID） | 关键验收 |
|---|---|---|---|
| **W20-A1** | `docs/adr/ADR-W01..W14.md` | 补齐 PRD §14.2 全部 **14 项前置 ADR**（WorkStore/v3、跨进程写锁、ContextCompiler、默认安全态、profile_hash、Worktree 共享缓存、后台监管、严格验收例外、Loopback Proxy、Wasm 盘缓存、ACP↔v3、Memory JIT/TTL、Cloud 443+单容器+`new-api`+EasyTier、审计脱敏） | 14 份 ADR 齐全且通过 `--check-docs` |
| **W20-A2** | `scripts/check_cpo_redlines.py` + `.github/workflows/gate-check.yml` | 落地 PRD §15.2 **CPO 8 红线自动化静态守卫**（扫描生产代码与用户可见文本：禁 `(node:`、`Cannot read properties`、`[paste #1undefined]`、`schema is false`、`npx`、`undici`、`CARGO_MANIFEST_DIR`、用户侧 `WP21` 术语、裸 `eprintln!`） | 脚本单测全绿并接入 CI |
| **W20-S1** | `kiana-json` (L0) | `KJ-PM-01/02/03/04/05/06`：行列号+脱敏报错、LLM Markdown 围栏/JSON5/Python 字面量修复、64 位整数补全、Windows UTF-8 BOM 自动剥离、Tab Pretty、修复坐标映射 | `kiana-json` nextest + WASM 7/7 |
| **W20-S2** | `kiana-sandbox` (L0) | `PM-03/04/05/06/07/08`：清零库内 `eprintln!` 与矛盾降级文案、放行容器 root `bwrap` + 透出探针 stderr、Landlock `/tmp`/`/proc`/`$HOME` 兼容、Seatbelt 报错带真实路径、`DEFAULT_ENV_ALLOWLIST` 补全 Windows/代理/CA、即时刷新 `bwrap` 缓存 | 宿主机 Landlock/bwrap/Win 交叉全绿 |
| **W20-S3** | `kiana-env` (L0) | `PM-05/06/07/08`：高频报错改三段式人话、30s 心跳/终止信号写明 stderr 归因、`skipped` 分离 stdout/stderr 统计、远端二进制补 `--help`/`-V`/`doctor` | `kiana-env` nextest + Win MSVC |
| **W20-S4** | `kiana-tui` (L1) | `TUI-PM-03/05/06/07`：清 `[paste #1undefined]`/SelectList 硬编码/Input 偏 1 列、主屏超宽安全截断不 panic、括号粘贴超时逃生舱、`CancellableLoader` 加 `(Esc to cancel)`、去 `Unbound`、Markdown 表格对齐 | `kiana-tui` nextest + 18 列窄屏压测 |
| **W20-S5** | `kiana-memory` (L1) | `MEM-02/06/07/08`：中文全角 `原因：`/`如何应用：` 兼容 + Unicode/短哈希 Slug + 精准 CJK Token 估算、清 Rust 调试痕与裸时间戳、`MEMORY.md` 改按活跃权重排序（不把中文顶出）、取消代码全量 HTML 转义 + 脱敏提示 | `kiana-memory` CJK 专项回归全绿 |
| **W20-S6** | `kiana-mcp` (L1) | `MCP-PM-04/05/06`：去 Node/V8 报错与 `User-Agent: node`、美化 OAuth 回调页（防缓存/非 200/端口池/IPv6）、默认 `clientInfo`、前置 URL 校验、去 `setTimeout` 归 1ms 怪癖 | 宿主机 `kiana-mcp` 全量 TCP PASS |
| **W20-S7** | `kiana-lsp` (L1) | `GAP-05/06/07`：保留并展示语言服务器 `stderr` 与退出码、三段式人话报错 + 可复制安装命令、修显式 `env` 丢失与无扩展名语言 ID + `disabled` 开关 | `kiana-lsp` nextest + real `rust-analyzer` |
| **W20-S8** | `kiana-codemode` (L1) | `CM-04/05/06/07`：超时/OOM/微任务标明卡在哪次调用、移除虚构 `searchTools` 与 Node 文案、兜底代码围栏/`Set`/`Map`/漏 `await` 变 `{}`、清晰 Rust 限额与全局 TS 声明 | `kiana-codemode` nextest 全绿 |
| **W20-S9** | `kiana-headless-protocol` (L1) | `PM-04/05/06/07`：清理 27 个被 `EventContext` 覆盖的 Schema description、外部审批 `allow` 免强传空 `"updatedInput":{}`、字段级脱敏报错、`JsonlLineReader` 超限显式报错与帧上限协商 | `kiana-headless-protocol` + Schema 快照 |
| **W20-S10** | `kiana-telemetry` (L1) | `PM-04/05/06`：统一 `KIANA_TELEMETRY=false`/`KIANA_OFFLINE=0`/`CAPTURE=1` 布尔真值表、OTLP 报错带非法值/来源/枚举、修路径脱敏正则吞斜杠命令与 `last_export_error` 恢复不清零 | 宿主机 `kiana-telemetry` OTLP 全绿 |
| **W20-S11** | `kiana-ai` (L2) | `GAP-03/05/06/07/10`：拆解 `HttpError` 终结 `"fetch failed"`、清 `npx` 文档/密钥回显/V8 `auth.json` 报错、删 `text_verbosity.rs` 裸写 stderr、兼容 `GOOGLE_API_KEY`/Win ADC、精准 CJK Token 估算器基础 | 宿主机 `kiana-ai` + WASM 7/7 |
| **W20-S12** | `kiana-chord` (L2) | `CHORD-PM-05/06/07`：修 `Frame::validate` 字段误报 + 补检 `resync.m`、订阅句柄 RAII 自动退订 + 修首次回调持锁自死锁、契约/SQLite 迁移报错补明细 | `kiana-chord` default + `sqlite-node` |
| **W20-S13** | `kiana-sdk` (L2) | `SDK-PM-04/05/06/07`：消除 `TextDelta`/`MessageUpdate` 暗坑（`text_delta()` / `Stream` / `prompt()`）、`KianaOptions` Builder/Clone/Debug 与闭包权限回调、补 `--yes`/`--approve`、Drop 超时主动中断子进程 | `kiana-sdk` + WASM 7/7 + Win MSVC |
| **W20-S14** | `kiana-agent-core` (L3) | `PM-06/07/08/09`：按 Unicode 字符窗口修复中文 LoopGuard 误报 + 定制脱困文案、未知工具 `Did you mean?`、`BudgetWarning` 人类时长与剩余量、Rust README 去 JS/V8 文案 | 宿主机 `kiana-agent-core` + WASM 7/7 |
| **W20-S15** | `kiana-durable` (L3) | `PM-DUR-04/05/06`：**`JsonlStorageOptions` 默认 `fsync: true`**、**`read` 等只读工具默认 `ReplayPolicy::Safe`**、清 JS/TS 报错 | `kiana-durable` JSONL/SQLite 全绿 |
| **W20-S16** | `kiana-core` (L4) + `kiana-env-client` (L4) | `PM-CORE-04/05/06`（`socks5h://`/代理归因/去 `undici` UA/统一 `KIANA_OFFLINE`/修 `/release-notes` 排序）+ `kiana-env-client PM-05/06/07`（修 Linux 超时盲跑 PowerShell 翻倍等 120s、去 Node 机器码、上传进度条 + `Ctrl+C`） | 宿主机 `kiana-core` + `kiana-env-client` |
| **W20-S17** | `kiana-permissions` (L5) + `kiana-session-core` (L5) | `PERM-06/07/08`（`web_fetch` 审批印域名、危险卡明示确认键与中英统一、`workspace` 放行 `RUST_BACKTRACE=1` 与引号内 `eval`/`exec`）+ `session-core PM-04/05/06/07`（三段式人话报错、`doctor`/`repair` 干跑预览、`/stats` 本地时区与坏文件路径、清理保护命名会话 + `.trash`） | `kiana-permissions` + `kiana-session-core` |
| **W20-S18** | `kiana-compaction` (L6) + `kiana-config` (L6) + `kiana-hooks` (L6) | **`kiana-hooks PM-01`（S 级 Must-Have：`matcher` 归一化大小写与工具别名）** + `PM-05/06/08`（HTTP Hook `if`/`once` 校验、人话报错、统一文档）；`kiana-compaction PM-02/05/06/07`（Plan/Skills 移出 `untrusted` + 5k tokens 预算、人话报错、禁调工具护栏、文件追踪补 `file_path`/`patch`）；`kiana-config PM-04/05/06`（修正登录引导、保留 `strict.rs` 单键精确诊断、`keybindings.json` 改坏不归零） | 三 crate 全量宿主机测试 + `env_registry` |

---

### Wave 21：Sprint 0 上层收口（L7–L15 全部 Quick-Win & 交互止痛针，13 切片，动态 8 并发）→ Gate 21

| 切片 ID | 目标范围 | 核心落地（PRD §15.3 Pack 0.1–0.3 + L7–L15 Quick-Win） | 关键验收 |
|---|---|---|---|
| **W21-S1** | `kiana-desktop-core` (L7) | `PM-05/06/07`：修复 4 处状态错配、延长 Sidecar 指数退避重连且健康重置计数、修超长崩溃行/中文标点/企业代理账密脱敏 | `kiana-desktop-core` Clippy/test 0 |
| **W21-S2** | `kiana-theme` (L7) | `THEME-05/06/07`：清 TypeBox/V8 报错并精准指出错写 token、浅色自定义主题继承 `light` 基座、修 `/theme` 预览光标旧色与 `(current)` 标记 | `kiana-theme` 全绿 |
| **W21-S3** | `kiana-ext-api` (L8) | `GAP-05/06/07`：默认审批卡尊重 `dangerous: true` 且单作用域不重复弹窗、区分超时与用户拒绝、统一 `timeout` ms 单位与 `ToolDefinition` 最小 Builder | `kiana-ext-api` 全绿 |
| **W21-S4** | `kiana-ui-kit` (L8) | `GAP-04/05/06/07`：消 `"•  to copy"`、新版词级 Diff 补 CJK 分词正则（终结中文整句反显）、倒计时防 `-1s/0s`、修窄屏吞键与 Logo 尊重 `NO_COLOR` | `kiana-ui-kit` 全绿 |
| **W21-S5** | `kiana-export` (L9) | `EXP-04/05/06/07`：网页标题/文件名优先 `/name`、查看器代码块一键 Copy + 思考可折叠 + 修 Esc/图片弹窗、去 Node 报错/自动建父目录/内存会话导出、可点击路径与防覆写 | `kiana-export` + JSDOM 全绿 |
| **W21-S6** | `kiana-tools` (L9) | `PM-04/05/06/07`：`edit` 补真实 `replaceAll` 去幽灵报错、`read` 开行号保续读脚注、Jupyter Notebook 分离图表与文本预算、升级工具渲染卡片、去 Node 堆栈 + ENOENT `Did you mean?` | `kiana-tools` 全绿 |
| **W21-S7** | `kiana-extensions` (L10) | `GAP-05/06/07`：清除加载失败泄露 `CARGO_MANIFEST_DIR`、统一注册校验防 panic 并透出 `package.json`/`.tsx` 告警、同名命令冲突明确报错而非静默改名 `:1/:2` | 宿主机 `kiana-extensions` 全绿 |
| **W21-S8** | `kiana-builtin-extensions` (L11) | `PM-05/06/07`：修 `kiana mcp -l` 废弃警告矛盾 + 空态引导、`codemode` 折叠保留 `Script error:` 与副作用警告、`/llama` 认 `HF_ENDPOINT` + 速度/ETA + 窄屏百分比 | 宿主机 `kiana-builtin-extensions` 全绿 |
| **W21-S9** | `kiana-resources` (L11) | `GAP-04/05/06`：清 V8/Node/MCP 行话、`kiana remove` 跨 Scope 纠错、`kiana list` 不伪装错误、Skill Frontmatter 宽容未引号冒号与清扫 `init.md` | 宿主机 `kiana-resources` 全绿 |
| **W21-S10** | `kiana-session` (L12) | `PM-01/04/05/06`：简单任务隐形托管、`/work create` 自动聚焦、收敛高频 `/work` 并**清零全部 10 个 `"not connected"` 空壳**、修 `/plan 重构登录模块` 无空格中文、清 13 位时间戳与 `"dropped thinking blocks=0"` 弹窗、`/worktree`/`/ide` 无参默认态、`/cost` 保留 4 位（`$0.0042`） | `kiana-session` 全绿 |
| **W21-S11** | `kiana-interactive` (L13) | `PM-01/04/05/06/07`：危险审批卡非 CSI-u 通用确认键（`Ctrl+Y`/安全键）+ 全审批支持 `Tab` 带意见拒回、`Ctrl+C` 1500ms 首按即提示、本地拦截未知 `/` 命令 + `/clear`/`/exit` 别名、失败乐观气泡自动撤销回填输入框、`/help` 瘦身可按 Enter 执行 | `kiana-interactive` 双构建 + Win MSVC |
| **W21-S12** | `kiana-rpc-print` (L13) + `kiana-coding-agent` (L14) | `rpc-print PM-05/06/07`（清 `(node:PID)`/V8 TypeError、可读 `message`/Origin 区分、SSE `X-Accel-Buffering: no` + `Last-Event-ID` + `-o` 尾换行）；`coding-agent PM-05/06/07`（全量 `--flag=value`、管道 `stdin`+`-p` `\n\n` 分隔、`@image` 智能缩放、统一语种、`config --help` 全 8 子命令、修 `doctor` 错位） | 宿主机两 crate 全量 + `KIANA_REQUIRE_MESH_TCP_TEST=1` |
| **W21-S13** | `kiana-host` (L15) + `kiana-evals` (L15) | `host HOST-PM-07/08/09`（安全输出配对凭证、修默认 `--cwd`、`--help`/`--version` 打 stdout + `--flag=value`、日志不毁 `$HOME`）；`evals PM-05/06/07`（移默认强制 `--sandbox` 与 3 死参数、去 Node/libuv 报错、实时打印逐题进度与耗时） | 两 crate 全绿 + Win MSVC |

- **Gate 21 验收**：`scripts/check_cpo_redlines.py` 0 违规；**G0 全部 6 场景 + G1 核心（`UX-02/03`）** PASS；37-crate 体验均分达 **≥ 6.8**。

---

### Wave 22：PRD Stage 1 — 高频日常编码心流、受管域名沙箱 Proxy、LSP 自愈、上下文防腐与 CJK 一等公民（14 切片，动态 8 并发）→ Gate 22

| 切片 ID | 目标范围 | 核心落地（PRD 第 4/6/7/8/10 章 Stage 1 Must-Have） | 关键验收 |
|---|---|---|---|
| **W22-S1** | `kiana-sandbox` (L0) | `PM-01/02/09/10`：**受管域名白名单 Loopback HTTP/HTTPS/SOCKS Proxy**（TLS 透传、防 DNS 外泄、crates.io/npm/pypi/github 预设、`sandbox.excluded`）、违规归因 `classify_denial` + 一键提权重试诊断卡、可继承 `sandbox.toml` 预设（`extends`）、Win `--no-sandbox` 保留文件护栏、降级 Landlock 状态栏持久提醒 | `SEC-01/03` 宿主机实测（受管 Proxy 放行白名单/阻断非法域名 + 违规归因卡） |
| **W22-S2** | `kiana-tui` (L1) | `TUI-PM-01/02/04/08/09`：`softWrap` 位图 + `noSelect` 掩码（备用屏智能选字还原软折行去边框 + 运行期切原生选字）、`tmux`/SSH/Wayland 诚实剪贴板（OSC 52 不盲报）、默认开启硬件光标修中文 IME、`NO_COLOR`/16 色/`tmux` 防黑底、`KIANA_REDUCED_MOTION`、防撞键默认键位 | 7 类终端矩阵冒烟（Apple Terminal / tmux+SSH / Wayland / NO_COLOR / 60 列） |
| **W22-S3** | `kiana-lsp` (L1) | `GAP-01/02/03/04/08/09`：扩充主流语言预设 + 识别项目本地虚拟环境、“编辑→诊断稳定等待→结构化回喂”闭环、补 `rename`/`codeAction`/`typeDefinition`/安全 `WorkspaceEdit`、响应索引进度 + 自动重试 `-32801` + 放宽 10s 超时 | `kiana-lsp` + `rust-analyzer` E2E |
| **W22-S4** | `kiana-ai` (L2) + `kiana-core` (L4) | `kiana-ai GAP-01/02/04/08/09`（Fast Mode/Verbosity 真实标记 + Anthropic 6× 费率、`RetryScheduled` 429/5xx 倒计时、自定义 OpenAI-compatible 最大公约数默认参数、9 套 OAuth SSH 感知/端口池、修 Thinking 静默升档与 `xhigh` 塌陷）；`kiana-core PM-CORE-01/02/03/07/08`（企业 CA/mTLS/代理 100% 透传、`rg`/`fd` 下载进度+镜像+手动指引、统一 `artifact://` UTF-8 安全分页、WSL/SSH 浏览器与诚实剪贴板） | 宿主机企业代理/TLS + 429 倒计时实测 |
| **W22-S5** | `kiana-agent-core` (L3) | `PM-01/02/03/04/05/10/11`：**真即时 Mid-turn Steering**（批次内协作式检查）、`TurnCapped`/`TimeCapped` 无工具 Final Turn、向 UI 透出预算预警/成本未知/LoopGuard 并消双重 `agent_end`、**读写/路径锁感知部分并行调度**、`ContextReport` 细化归因、`abort` 后清理半截 ToolCall 支持一键 `continue_()` | `kiana-agent-core` + WASM 7/7 |
| **W22-S6** | `kiana-permissions` (L5) | `PERM-01/02/03/04/05/09/10/11`：统一持久化判定+自校验根治「总是允许」死循环、按严→宽重排模式不吞 `workspace`、默认推荐 **`proceed-in-sandbox`** + 可选 **`auto_review`**、五域 `allowlist.json`（含 `match`/`not_match` 自测）、硬编码防误删 `/` `$HOME` 父目录、外部 **`delegate`** 权限裁决协议、上线 `kiana permissions check` 干跑与规则溯源、PowerShell 只读白名单、会话临时批准可查可撤 | `UX-02` + `kiana permissions check` 实测 |
| **W22-S7** | `kiana-compaction` (L6) | `PM-01/03/04/08/09/10`：三段保活压缩模板（Session Intent / Play-by-Play / Artifact Trail，不隐关键报错）、状态栏距自动压缩 ≤15% 提前预告、精准 CJK Token 估算联调、压后展示释放 Token 与恢复清单且不粗暴清屏、`/compact <focus>` 与局部压缩、`Esc+Esc` 四态 Rewind（`Summarize from here`） | `CTX-03` 满窗 PTL 脱困 + WASM 7/7 |
| **W22-S8** | `kiana-config` (L6) | `PM-01/02/03/07/08`：上线 **`kiana inspect [--json]`**（11 层逐键溯源 `[enterprise]/[cli]/[project-frozen]/[user]/[claude-compat]` 与冲突告警）、透明 Workspace Trust 弹窗明细清单（禁一键永久信任 `$HOME`/`/tmp`）、修切模式丢登录态与提前刷新、238 个嵌套 Schema 字段补描述 + JSONC、热重载真假反馈与需重启标注 | `SEC-02` + `kiana inspect` 实测 |
| **W22-S9** | `kiana-theme` (L7) + `kiana-ui-kit` (L8) | `THEME-01/02/03/04/08/09/10`（YAML/TOML/SQL/Dockerfile/Makefile/TSX 真实高亮、8–10 套热门主题含 Daltonized 色盲友好与高对比度、`/theme` 模糊搜索与宽预览）；`UIKIT GAP-01/02/03/08/09/10`（`edit` 接入新版 Diff + 宽屏 Side-by-Side + 可视行分页 + 二进制上下文、`AuthUrlComponent` OSC 8 能力探测、`BorderedLoader` 动态阶段文案与耗时、去硬编码英文） | 主题 WCAG 4.5:1 + CJK Diff 视觉回归 |
| **W22-S10** | `kiana-tools` (L9) | `PM-01/02/03/08/09/10/11`：**`bash` Background Jobs**（`run_in_background`/`bash_output`/`bash_stop`/端口就绪/退出自动回收）+ **交互式 PTY 托管**；**`read` 流式 `offset/limit` 破 256KB 锁死 + 接线 `ReadTextSettings` 默认行号**；解除 `lsp.rs` 默认禁发现短路 + `edit` 落盘自动触发增量 LSP 诊断；提交前 **Secret Shield**（规则+熵值阻断 `git commit/push` 密钥泄漏）；`grep` 多输出/跨行/排除 `.git`；文件级 `undo_edit` | `kiana-tools` 650+ 用例 + Secret Shield 红队 |
| **W22-S11** | `kiana-resources` (L11) | `GAP-01/02/03/07/10`：**Skill `$name` 命名参数替换**与 `/skill:` 引号解析、**`.kiana/rules/*.md` 四态触发器**（`always_on`/`glob`/`model_decision`/`manual` + `excludeAgent`）、多生态兼容（`AGENTS.override.md`/`CLAUDE.md`/`.github/copilot-instructions.md`）、`/instructions` 依赖树诊断 + 显式截断/断链 `@import` 报错、统一 `/init`/`/review`/`/security-review` 模板与 **`/skillify`** | `kiana-resources` 全绿 |
| **W22-S12** | `kiana-session` (L12) | `PM-03/07/08/09`：Plan Mode 审批补「带意见退回」与「清空上下文执行」并消 10 分钟超时死锁、目标导向 **`/handoff <目标>`**（生成可编辑交接草稿起新干净会话）、交互模式默认开后台任务对齐 Schema、429/503 回退作用域与 Fast Mode 冷却提示、打磨 `/commit`/`/pr`/`/review`/`/worktree` | `kiana-session` + `/handoff` E2E |
| **W22-S13** | `kiana-interactive` (L13) | `PM-02/03/08/09/10/11`：**零退出首次向导**（本地 Ollama/LM Studio/vLLM 自动探测 + 42+ Provider 模糊搜索 + 原地粘 Key/OSC 8 OAuth 即测连通 + 默认 Opt-out 遥测 + `Esc`/`←` 回退）、`WorkbenchOverlay` 自然语言交互面板（`a/d` 就地审批，清 `WP21`）、`Ctrl+P` **Prompt Enhancer**、统一中英文 i18n、`Ctrl+R` 历史模糊搜索/跨会话草稿/Vim 模式、`/rewind` 文件变更预览 | `UX-01/02` + `CJK-01` 实测 |
| **W22-S14** | `kiana-coding-agent` (L14) | `PM-01/02/03/04/08/09/10/11`：`--help` P95 **< 10ms** 分层分组帮助、首屏 **< 100ms** 异步 `doctor`、无头缺 Key 标准报错、**`web_fetch` 接线真实抽取模型取消 200 字腰斩**、上线 **`/schedule` & `kiana schedule`** 并修复 `grace_minutes` 清零 96.7% Missed、上线 **`kiana readiness [--fix]`**（8 支柱诊断）与可选 `kiana wiki`、Shell 补全 + 格式化 `kiana stats` | `UX-01` 50 次冷启基准 + Cron 0% Missed |

- **Gate 22 验收**：**G1 全量（`UX-01`, `UX-02`, `UX-03`, `CJK-01`）+ G2a（`CTX-03`）** 100% PASS。

---

### Wave 23：PRD Stage 2A — 三大王牌底座（PTC 升格、四层防毒 Memory、Hooks 2.0、MCP/Toolbox、扩展生态）（10 切片，动态 8 并发）

| 切片 ID | 目标范围 | 核心落地（PRD §6.4 / §7.1 / §8.3 / §10.2–10.3） | 关键验收 |
|---|---|---|---|
| **W23-S1** | `kiana-codemode` (L1) | `CM-01/02/03/08/09`：**Cranelift Wasm 编译产物磁盘缓存**（按引擎指纹 keyed，命中 **< 50ms**；冷编译绝不倒扣脚本 `timeout_ms` + UI 预热提示）、执行前静态工具意图扫描与流式调用钩子、>32 并发内部队列限流而非硬熔断、输出首尾截断保 `store()`、弱模型连续 2 次语法错自动降级回原子工具循环、全部宿主桥接 100% 穿透权限/Hook/沙箱 | **`PTC-01`**（≥20 次读/搜聚合输入 Token 降 ≥50% + 越权读 `~/.ssh` 被拦截 + 缓存 <50ms） |
| **W23-S2** | `kiana-memory` (L1) | `MEM-01/03/04/05/09/10/11`：**`Balanced` 预设可信工作区默认开启**；完善四层分域（`UserGlobal`/`ProjectShared`(`repo_fingerprint`)/`DeviceLocal`(`device_id` 🔒 + 脱敏 **`EnvCapabilityCard`**)/`EphemeralSession`）与冲突优先级；**28 天自动 TTL 衰减**；`remember/forget/search/clear` 自助闭环 + 折叠召回徽标 + **零打扰「写入回执胶囊」** + 可选 Pending 人审卡 + `/memory` 三栏 Tab + **`/dream`** 归并 + Claude Code memdir 导入 | **`CTX-01`** 线缆层实测 + `[STALE]` 核验 + `DeviceLocal` 严拒云出站 |
| **W23-S3** | `kiana-mcp` (L1) | `MCP-PM-01/02/03/07/08/09`：补齐遗留 **`2024-11-05` HTTP+SSE 传输与自动降级**、补齐现代原语 **Elicitation / Sampling / Tasks / 资源订阅 / 日志控制**、加固 OAuth（RFC 7009 吊销/防写链毒化）、stdio 保留退出码/stderr + CJK 不乱码 + 404 会话自愈 | 宿主机 HTTP+SSE/Streamable HTTP 全绿 |
| **W23-S4** | `kiana-chord` (L2) + `kiana-session-core` (L5) | `CHORD-PM-01/02/03/04/08/09`（Schema 报错内联建议、`WireError` 链保真、字节预算背压、结构化 key diff、`OutputBuffer` 完整去 CSI + 文件级 Work 倒排索引 **`find_work_by_file`**）；`session-core PM-01/02/03/08/09`（轻量元数据索引 + 跨会话全文检索、修 `/stats` 分支重复计费 + Prompt Cache 省钱归因、锁冲突占锁者与只读逃生、人工/自动标题隔离 + 核心 Markdown 导出） | `find_work_by_file` + `/stats` 树去重回归 |
| **W23-S5** | `kiana-hooks` (L6) | `PM-02/03/04/07/09/10`：**`PreToolUse` `updatedInput` 动态改写（重过 Schema）** + 退出码 `2` 回灌 `stderr` + 安全类默认 **Fail-Closed** + **子代理强制继承** + 上线 `/hooks` 透明审批面板（不让 `statusMessage` 遮蔽真实命令）+ **`kiana hooks test`** 离线干跑 + JSON Schema + 自然语言建 Hook + Prompt Hook 轻量模型容错 JSON | `kiana hooks test` + Fail-Closed 红队测试 |
| **W23-S6** | `kiana-ext-api` (L8) | `GAP-01/02/03/04/08/09/10`：发布官方 **`@kiana/ext` `.d.ts` 类型声明包**与扩展手册、开放 **Work 生命周期钩子与只读视图**、提供**持久化 KV 存储 API**、高阶交互 UI（密码掩码/富选项/取消态）、收拢扁平根导出、注册失败返 Result 不 panic | `.d.ts` `tsc --noEmit` 校验 + 单测全绿 |
| **W23-S7** | `kiana-export` (L9) | `EXP-01/02/03/08/09`：上线 **`/export --md --redact --copy`**（干净 Markdown + 默认密钥脱敏 + `--branch-only` 默认防泄密 + 剪贴板直出）、完整渲染 Work/Subagent 子会话/精确 Usage 与工具卡片、导出页明暗切换/移动端/打印 PDF 优化 | `/export --md --redact` 密钥脱敏回归 |
| **W23-S8** | `kiana-extensions` (L10) | `GAP-01/02/03/04/08/09/10`：嵌入式 TS 转译接入 **SourceMap 行号还原**、`/reload` 真实接线 `ExtensionHost::reload()`（含多文件与失败回滚）、`/extensions` 权限边界与管理面板、扩展卡死/悬空保护主界面 + 一键禁用、`console.log` 入专属日志缓冲、`init`/`check` 脚手架 + 远端插件 Commit SHA 锁定 | 热重载失败回滚 + SourceMap 行号精准断言 |
| **W23-S9** | `kiana-builtin-extensions` (L11) | `PM-01/02/03/04/08/09`：统一 **Local Models 自动发现层**（Ollama `:11434` / LM Studio `:1234` / vLLM / `llama-server`）、`/mcp` 明细/单工具启停/健康诊断/`/mcp reload`、项目 MCP 审批明示完整 `command`/`args`/URL、**`sandbox.mcpSandboxing: true` + `KIANA_MCP_*` 密钥物理隔离**、ToolSearch 动态懒加载（`plugin.json` Keywords/`globs`）、零样板 **`Toolbox` 协议**（`KIANA_TOOLBOX` / `.kiana/toolbox/` `TOOLBOX_ACTION=describe|execute`） | `SEC-01/03` MCP 沙箱与 `KIANA_MCP_*` 物理隔离实测 + Toolbox E2E |
| **W23-S10** | `kiana-resources` (L11) | `GAP-08/09`：包管理展示能力清单/版本变更/超时取消、`/bug` 上传前载荷预览与全量密钥/路径脱敏、接入 `agent-plugins.org` `plugin.json` 扩展字段与 Workflow Bundles 清单解析（为 Wave 27 Kiana Hub 奠基） | `kiana-resources` 包与脱敏测试全绿 |

---

### Wave 24：PRD Stage 2B — 双向 ACP v1/v2 完整体 + Desktop 三栏指挥台与 Multi-buffer 审查台（7 切片，动态 7 并发）→ Gate 24

| 切片 ID | 目标范围 | 核心落地（PRD §9.1–9.2） | 关键验收 |
|---|---|---|---|
| **W24-S1** | `kiana-headless-protocol` (L1) | `PM-01/02/03/08/09/10`：CLI 静态导出版本化 JSON Schema 与 TS 类型、对齐 `StreamEvent` 缺失事件与 `initialize`/取消帧、`ResultObject` 补结构化错误原因与耗时、**语义化 CI 退出码（`0/2/3/4/5/130`）**、`--json-schema` 放开顶层数组 | Schema 黄金导出 + 退出码回归 |
| **W24-S2** | `kiana-desktop-core` (L7) | `PM-01/02/03/04/08/09/10`：接通全部 `SuggestedAction` 真实自救动作、补齐 27/30 错误码引导、远控 Mesh/访客写审批待审队列 + 批量审批（`approval.decide_batch`）、应用内更新完整生命周期（进度/日志/Win 锁文件安全切换）、`DesktopStateV1` 多屏防跑偏与损坏备份、深链排队 + `EVENT_QUEUE` 背压 + 一键脱敏诊断包 | `kiana-desktop-core` Clippy/test 0 |
| **W24-S3** | `kiana-session` (L12) | 落地 **ACP Client 异构执行器适配器**（`harness.type = "kiana" | "acp"`，按需驱动本机外部 Claude Code / Codex / Junie 在隔离 Worktree 运行子任务；严格执行 Child Session 权限不越界、弹窗展示真实 `kind`/`locations`/命令而非代理自撰 `title`、`locations` 永不授予越界读写权） | `ACP-01` Client 侧权限防越界红队测试 |
| **W24-S4** | `kiana-rpc-print` (L13) | `PM-01/02/03/04/08/09/10`：**补全标准 ACP v1/v2 服务端四项关键语义**（`idempotencyKey` 断线幂等去重、Background Work 状态上报、单粒度 `tool_call/cancel` & `terminal/cancel` & `$/cancel_request`、Follow Mode `locations`）；建立 `Thread → Turn → Item` ↔ Protocol v3 统一映射层；`kiana --serve` 活控制面/配对码续期/CORS 修复；Print 模式长任务 stderr 进度可见 | **`ACP-01`** 双向完整往返 + `mesh_live_e2e` |
| **W24-S5** | `kiana-coding-agent` (L14) | 接入 `kiana --acp` 正式一等参数（对齐 Zed/JetBrains/Neovim/VS Code）、透传语义化 CI 退出码（`0/2/3/4/5/130`）、`kiana schema export` 导出版本化协议 Schema、`--log-prompt-usage` 本地审计日志 | `kiana --acp` 真实二进制冒烟 + 退出码实测 |
| **W24-S6** | `kiana-host` (L15) | `HOST-PM-01/02/03/04/05/06/10`：彻底解除单进程锁死单目录限制（**多项目/多 Worktree 并发 Spaces 热切**）、**声明式常驻 `sidecar.json` 生命周期监管**（`restart_policy` + 独立数据目录）、`E_SESSION_BUSY` 显占锁者支持只读旁观、背压与关停宽限期、`--doctor` 与编辑器 ACP 配置生成 | `kiana-host` 多 Space + Sidecar + Win MSVC |
| **W24-S7** | `desktop/src-tauri/` + `desktop/ui/` | **Tauri 桌面指挥台满血化**：三栏多代理监工布局（左 Command/Work Tree + `NeedsApproval` 置顶 + Automations Inbox；中 Conversation + Lakeview 折流 + Inline Diff；右 Auxiliary Pane：Artifacts **划选段落行内批注** + Subagents/Terminals/ContextRevision）；**Multi-buffer 逻辑分组 Diff 审查台**（Logical Diff Grouping + Move Detection + Hunk 留/拒 + Toast Undo + 批量行内评论打包回传）；Sidecar 断连只读浏览 + 快照水位 Resync + 全部自救按钮接通 | **`DESK-01`** + `check_desktop_isolation.py` + `desktop/ui` Vitest + `vite build` |

- **Gate 24 验收**：**G2b + G3（`PTC-01`, `ACP-01`, `CTX-01`, `DESK-01`）** 100% PASS。

---

### Wave 25：PRD Stage 3A — Work-Centric 双层独立验收完整体 + 远端 SSH/Docker + 多语言 SDK + OTLP + 真机科学证伪实验（11 切片，动态 8 并发）→ Gate 25

| 切片 ID | 目标范围 | 核心落地（PRD §5.2–5.5 / §6.1 / §9.4.3 / §10.4 / §12.3） | 关键验收 |
|---|---|---|---|
| **W25-S1** | `kiana-env` (L0) | `PM-01/02/03/04/09/10/11/12`：**废除弱网断网 30s 强杀任务（断线保活 + 水位续传）**、超 256MiB Spill 截断保活不反杀、`SIGINT`/`SIGTERM` 优雅退出窗口、远端协议接通持久化 `BashSession` 与非 PTY stdin、PTY 重放缓冲/大粘贴 EAGAIN、login shell 补 PATH | `kiana-env` 断网 >60s 保活实测 |
| **W25-S2** | `kiana-telemetry` (L1) | `PM-01/02/03/07/08/09/10`：隐私档位自查视图、修复 Langfuse/Jaeger OTLP 401/404（Header URL 解码/按配发信号/修 gRPC 校验）+ **`kiana telemetry test`** 预检、`render_trace` 升级为人类可读耗时/成本瓶颈摘要、Span 费用属性/gzip/Sampler/本地 Chrome Trace 导出 | 宿主机 OTLP 预检 + Trace 摘要单测 |
| **W25-S3** | `kiana-durable` (L3) | `PM-DUR-01/02/03/07/08/09/10`：**崩溃重启三栏恢复预演摘要卡**（跳过 / 安全重跑 / 需人工对账）、本地存储 `stats`/`prune`/`compact` 治理与单行损坏抢救、运行期暂停/阶段停留耗时、无人值守超时与静默卡死探测、离线重放验证与脱敏诊断包 | **`DUR-01/02/03`** 故障注入（`SIGKILL`/`ENOSPC`）100% PASS |
| **W25-S4** | `kiana-env-client` (L4) | `PM-01/02/03/04/08/09/10`：兼容 `~/.ssh/known_hosts` 与指纹交互、支持 `ControlMaster`/跳板机/2FA/SSH Agent 转发、支持 **Docker / Podman / DevContainer** 一键接入、断线状态订阅与保活续传、`kiana ssh doctor` | `kiana-env-client` 全绿 |
| **W25-S5** | `kiana-sdk` (L2) + `sdks/typescript/` + `sdks/python/` | `SDK-PM-01/02/03/08/09/10`：Rust SDK 默认只读安全基线 + 细分 `SdkError` + 自定义工具/多模态/泛型输出/Mock 替身；基于稳定无头协议推出官方薄封装 **`@kiana/sdk`（TypeScript）** 与 **`kiana-sdk`（Python）** 并配 E2E 测试 | Rust + TS + Python SDK 真实二进制冒烟 |
| **W25-S6** | `kiana-session` (L12) — **Work-Centric 契约先行与独立双层验收完整体** | ① 前置 **Confidence Scoping（High/Medium/Low）**；② Standard Spec & Quick Spec 生成 `.kiana/specs/<work>/validation-contract.md`（EARS）+ `validation-state.json` + `.kiana/services.yaml`；③ 强制四段结构化回执 + **Lakeview 分层实时进度流** + 子代理审批冒泡 + 修复 `task_resume` 吞结果 + `Ctrl+B` 前台转后台；④ **单一强制 `ContextCompiler` A→B→A 零泄露隔离** + 版本化事实局部失效 + `ContextRevision`；⑤ **双层验收闭环**：`Planning Critic` + Layer 1 确定性验证（含可选 `proptest`/`Hypothesis`/`fast-check` PBT 引导与反例归因）+ Layer 2 独立只读 Scrutiny/User-Testing Validator（含 `playwright-cli` 截图存证）+ 高难任务 `--parallel N` **Test-Time Scaling `clean_patch` 去重剪枝** + 严格 `Submitted ≠ Accepted` / `acceptance_key` 绑定 / 多 Worker 组合版本再验收 | **`SDK-01`, `ORCH-01`, `CTX-02`, `WORK-01`, `VER-01`** 全部实测 PASS |
| **W25-S7** | `kiana-coding-agent` (L14) | 正式暴露 **`kiana ssh <host> [path]`**、**`kiana docker <container|image>`**、**`kiana remote pull <run-id> [--apply]`**、**`kiana telemetry test`** 与崩溃恢复预演卡 TUI 接入 | **`REM-01`** 实测 PASS |
| **W25-S8** | `kiana-evals` (L15) | `PM-01/02/03/04/08/09/10`：双轨 CLI（`run`/`list`/`inspect`/`diff`/`doctor`）、任务级指纹增量缓存与断点续跑/`--retry-failed`、逐题失败归因轨迹回放、并发评测与瞬态重试、`evals diff` PR 对比报告；落地 **PRD §12.3 三组科学证伪对照实验框架**（Control 单 Agent vs Treatment A PM+单 Worker vs Treatment B PM+并行+PTC，输出独立验收率/False Completion Rate/A→B→A 破坏率/全链路 Token 与耗时报告，校验 OQ-01..05） | **`COMP-01`** + 证伪实验脚本可复现跑通 |

---

### Wave 26–27：PRD Stage 3B/3C — 唯一常驻云端主 PM、`new-api` 独立计费、EasyTier P2P 多机协同、移动 PWA/IM 与 Kiana Hub（12 切片，动态 8 并发）→ Grand Gate IV

> **⚠️ 架构位置核查说明（已获用户拍板 · 2026-12-03）**：
> 1. 云端控制面与移动端 PWA 位于独立兄弟仓库 **`/home/ctyun/code/kiana-cloud`**（`worker/`、`web/`、`deploy/`、`docs/`，零 npm 依赖，`npm test` 独立验收），与 `/home/ctyun/code/kiana` 零 Cargo 锁冲突，可直接与 Rust 切片跨仓并发填满 8 并发槽位！
> 2. **EasyTier（`--no-tun --use-smoltcp`）** 采用**可选托管侧车二进制**形态（由 `kiana-host` / `kiana-rpc-print` 生命周期监管），绝不膨胀主二进制体积或破坏 7/7 WASM 严格可移植环。
> 3. **执行节奏**：已获确认直接按 8 并发连续推进 **Wave 20 → Wave 27 + Grand Gate IV**，每片独立审核 + 宿主机实跑验收。

| 波次/切片 | 目标范围 | 核心落地（PRD §6.4 / §9.3–9.5 / §10.5） | 关键验收 |
|---|---|---|---|
| **W26-S1** | `cloud/kiana-worker/` (边缘 + 单容器双模) | **唯一常驻云端主 PM**：将 7 个 WASM 严格可移植 Rust 内核编为 `wasm32-unknown-unknown` 嵌入原生 Wasm 沙箱（零 `wasmtime` 嵌套）；同时提供 **Cloudflare Workers + Durable Objects** 与 **单容器 Node/Docker + SQLite 自托管版**；按 `seq` 水位 WSS/SSE 广播全端实时同步时间线（统一 Home 对话 + 按 Work 归档侧栏 + 设备上下文胶囊） | 双模部署均跑通单测与多端实时同步 E2E |
| **W26-S2** | `cloud/kiana-worker/` + `kiana-config` | **原版 `new-api`（零魔改）独立账号按量计费**：用户注册/登录自动绑定独立 `new-api` User Token；BYOK/官方池双轨切换；4 道防烧钱护栏（派单前预估、无人值守单 Work 硬帽 80% 预警/100% 体面暂停、完工账单展示 Prompt Cache + PTC 省钱归因、新用户小额体验金） | 多账号独立 Token 隔离与硬帽熔断测试 |
| **W26-S3** | `cloud/kiana-worker/` + `kiana-memory` | **四层记忆云同步闭环**：服务端按 `user_id` 同步 `UserGlobal`、按 `repo_fingerprint` 同步 `ProjectShared`、**协议层硬拒绝 `DeviceLocal` 原件**并仅接收/索引只读脱敏 **`EnvCapabilityCard`** 供云主 PM 智能跨机派活 | `DeviceLocal` 拒收红队测试 + 跨机能力路由测试 |
| **W26-S4** | `kiana-rpc-print` + `kiana-host` + `kiana-coding-agent` | **`MeshTransport` 双模通信 + EasyTier（`--no-tun` 用户态）P2P 快车道**：`kiana login`/扫码零配置入网；控制面走云端 443 出站 WSS + X25519 E2EE；电脑↔电脑大 Diff / 实时 PTY / `WIP Patch Bundle` 经 `easytier-core --no-tun --use-smoltcp`（推荐托管侧车，免 root 不碰路由表）P2P 直连，对称 NAT 无感回落云中继；异地 `task_dispatch` 到达后必二次穿透目标机权限/沙箱/Workspace Trust | P2P 直连 + 回落中继 + 本地安全主权红队 |
| **W26-S5** | `kiana-session` + `kiana-rpc-print` + `desktop/` | **4 大多设备现实边缘兜底**：① 目标设备离线弹出三选一智能卡（唤醒队列 / 改派在线设备 / 按需云容器）+ 运行防休眠；② 换机 **Auto-Park & Resume**（合盖/暂停自动打加密轻量 `WIP Patch Bundle` 附着 Work，新机一键恢复本地 Worktree 或遥控原机）；③ **多端审批防轰炸**（活跃端静音 + 20s 离座升级 + `decision_seq` CAS 全端瞬时消散）；④ 断网 **`Offline Local Mode`** + 联网合并卡 | 4 大边缘场景完整端到端仿真回归 |
| **W27-S1** | `web/` PWA（移动专属交互） | **移动端 4 大专属碎片交互**：① 按住语音派活（Voice-to-Work → 云主 PM 整理可勾选需求卡）；② 10 秒秒懂 Lakeview 进度流 + 设备角标（`[🖥️ 公司Linux ⚡P2P]`）；③ 拇指友好三类审阅卡（Plan 行内批注 / 红黄绿风险审批含语音拒因 / Playwright 截图与逻辑 Diff 验收卡）；④ 顶部常驻「急停 & 回滚」按钮 + 黄金 3 分钟 Aha Moment 引导 | `web/` Vitest + `tsc --noEmit` + `build --check` |
| **W27-S2** | `kiana-rpc-print` + `kiana-coding-agent` + `cloud/kiana-worker/` | **本地 `/gateway` 扫码 + 企微/飞书/钉钉免公网 IP 长连接**：`kiana --serve` + `/gateway` 局域网/隧道 QR 码直连；企业微信/飞书/钉钉免公网 IP 长连接与结构化交互审批卡片（HMAC/签名防重放 + `decision_seq` CAS） | 宿主机 `/gateway` + IM 卡片验签 E2E |
| **W27-S3** | `kiana-resources` + `kiana-extensions` + `cloud/kiana-worker/` + `web/` + `desktop/` | **Kiana Hub 云端应用市场**：基于 `kiana-resources/src/package/` + `integrity.rs` + `wasm_host`，统一 `agent-plugins.org` `plugin.json` 覆盖 6 类资源（Skills / Prompts / MCP / Agent Profile / TS·WASM Extensions / Themes & Rules）+ **Workflow Bundles（Keywords/`paths` glob 懒加载）**；三级安全信任（Tier 1 注入检测 / Tier 2 官方 Verified Commit SHA + SHA-256 锁定 / Tier 3 社区/私有冻结至 `--trust` + 企业白名单锁）；`/skillify` → **`kiana publish [--private|--team|--public]`** + 账号 `PortableProfile` 一处安装全端同步 | Hub 发布/安装/SHA 篡改拒收/懒加载全链路 E2E |
| **W27-S4** | 全仓 37 Crates + `desktop/` + `web/` + `cloud/` | **Grand Gate IV 全仓终验与 389/389 PM 复评闭环**：① 逐项跑通 **G0–G5 全部 22 项真实二进制门禁**；② 跑通 **7 类真实开发环境冒烟矩阵**与 **CPO 8 红线**；③ 全仓 37/37 Clippy 0 + 架构 5/5 + WASM 7/7 + 宿主机全套测试；④ 更新 37 Crates 五维体验复评台账（目标综合均分 **≥ 8.2，0 个 Crate < 7.0**）并落盘 §12.3 科学证伪报告 | **Grand Gate IV 100% PASS** |

---

## 四、37 Crates × 389/389 PM 条目波次落位校验矩阵（零遗漏核对）

| 层 | Crate（现分 → 目标） | Quick-Win（Wave 20–21） | Must-Have（Wave 20–25） | Should/Nice（Wave 22–27） |
|---|---|---|---|---|
| L0 | `kiana-json` (5.4→8.2+) | W20-S1 (`KJ-PM-04/05/06`) | W20-S1 (`KJ-PM-01/02/03`) | W23/25 (`KJ-PM-07..10`) |
| L0 | `kiana-sandbox` (5.4→8.5+) | W20-S2 (`PM-05/06/07/08`) | W20-S2 (`PM-03/04`) + W22-S1 (`PM-01/02`) | W22-S1/W25 (`PM-09..11`) |
| L0 | `kiana-env` (6.2→8.5+) | W20-S3 (`PM-05/06/07/08`) | W25-S1 (`PM-01/02/03/04`) | W25-S1 (`PM-09..12`) |
| L1 | `kiana-tui` (6.0→8.5+) | W20-S4 (`TUI-PM-05/06/07`) | W20-S4 (`03`) + W22-S2 (`01/02/04`) | W22-S2/W24 (`08..10`) |
| L1 | `kiana-memory` (4.8→8.3+) | W20-S5 (`MEM-06/07/08`) | W20-S5 (`02`) + W23-S2 (`01/03/04/05`) | W23-S2/W26-S3 (`09..11`) |
| L1 | `kiana-mcp` (5.6→8.3+) | W20-S6 (`MCP-PM-04/05/06`) | W23-S3 (`MCP-PM-01/02/03`) | W23-S3/W25 (`07..10`) |
| L1 | `kiana-lsp` (4.4→8.2+) | W20-S7 (`GAP-05/06/07`) | W22-S3 (`GAP-01/02/03/04`) | W22-S3/W25 (`08..10`) |
| L1 | `kiana-codemode` (6.0→8.6+) | W20-S8 (`CM-04/05/06/07`) | W23-S1 (`CM-01/02/03`) | W23-S1/W25 (`08..10`) |
| L1 | `kiana-headless-protocol` (5.0→8.3+) | W20-S9 (`PM-04/05/06/07`) | W24-S1 (`PM-01/02/03`) | W24-S1/W25 (`08..11`) |
| L1 | `kiana-telemetry` (5.0→8.2+) | W20-S10 (`PM-04/05/06`) | W25-S2 (`PM-01/02/03`) | W25-S2 (`07..10`) |
| L2 | `kiana-ai` (5.4→8.4+) | W20-S11 (`GAP-05/06/07`) | W20-S11 (`03`) + W22-S4 (`01/02/04`) | W20-S11/W22-S4/W25 (`08..11`) |
| L2 | `kiana-chord` (5.4→8.2+) | W20-S12 (`CHORD-PM-05/06/07`) | W23-S4 (`CHORD-PM-01/02/03/04`) | W23-S4/W25 (`08..10`) |
| L2 | `kiana-sdk` (4.8→8.3+) | W20-S13 (`SDK-PM-04/05/06/07`) | W25-S5 (`SDK-PM-01/02/03`) | W25-S5 (`08..10`) |
| L3 | `kiana-agent-core` (5.8→8.5+) | W20-S14 (`PM-06/07/08/09`) | W22-S5 (`PM-01/02/03/04/05`) | W22-S5/W23 (`10..12`) |
| L3 | `kiana-durable` (5.6→8.4+) | W20-S15 (`PM-DUR-04/05/06`) | W25-S3 (`PM-DUR-01/02/03`) | W25-S3 (`07..10`) |
| L4 | `kiana-core` (5.4→8.3+) | W20-S16 (`PM-CORE-04/05/06`) | W22-S4 (`PM-CORE-01/02/03`) | W22-S4/W25 (`07..10`) |
| L4 | `kiana-env-client` (3.2→8.0+) | W20-S16 (`PM-05/06/07`) | W25-S4/W25-S7 (`PM-01/02/03/04`) | W25-S4 (`08..10`) |
| L5 | `kiana-permissions` (5.6→8.6+) | W20-S17 (`PERM-06/07/08`) | W22-S6 (`PERM-01/02/03/04/05`) | W22-S6 (`09..11`) |
| L5 | `kiana-session-core` (6.2→8.5+) | W20-S17 (`PM-04/05/06/07`) | W23-S4 (`PM-01/02/03`) | W23-S4/W25 (`08..10`) |
| L6 | `kiana-compaction` (5.6→8.4+) | W20-S18 (`PM-05/06/07`) | W20-S18 (`02`) + W22-S7 (`01/03/04`) | W22-S7/W25 (`08..11`) |
| L6 | `kiana-config` (5.8→8.5+) | W20-S18 (`PM-04/05/06`) | W22-S8 (`PM-01/02/03`) | W22-S8/W26-S2 (`07..10`) |
| L6 | `kiana-hooks` (5.0→8.4+) | W20-S18 (`PM-05/06/08`) | W20-S18 (`PM-01`) + W23-S5 (`02/03/04`) | W23-S5/W25 (`07/09..11`) |
| L7 | `kiana-desktop-core` (5.2→8.3+) | W21-S1 (`PM-05/06/07`) | W24-S2 (`PM-01/02/03/04`) | W24-S2/W26-S5 (`08..11`) |
| L7 | `kiana-theme` (5.2→8.4+) | W21-S2 (`THEME-05/06/07`) | W22-S9 (`THEME-01/02/03/04`) | W22-S9/W25 (`08..11`) |
| L8 | `kiana-ext-api` (4.8→8.2+) | W21-S3 (`GAP-05/06/07`) | W23-S6 (`GAP-01/02/03/04`) | W23-S6/W25 (`08..11`) |
| L8 | `kiana-ui-kit` (5.2→8.5+) | W21-S4 (`GAP-04/05/06/07`) | W22-S9 (`GAP-01/02/03`) | W22-S9/W24 (`08..10`) |
| L9 | `kiana-export` (5.0→8.3+) | W21-S5 (`EXP-04/05/06/07`) | W23-S7 (`EXP-01/02/03`) | W23-S7/W25 (`08..10`) |
| L9 | `kiana-tools` (5.8→8.6+) | W21-S6 (`PM-04/05/06/07`) | W22-S10 (`PM-01/02/03`) | W22-S10 (`08..11`) |
| L10 | `kiana-extensions` (5.2→8.3+) | W21-S7 (`GAP-05/06/07`) | W23-S8 (`GAP-01/02/03/04`) | W23-S8/W27-S3 (`08..11`) |
| L11 | `kiana-builtin-extensions` (5.6→8.5+) | W21-S8 (`PM-05/06/07`) | W23-S9 (`PM-01/02/03/04`) | W23-S9/W25 (`08..10`) |
| L11 | `kiana-resources` (5.8→8.5+) | W21-S9 (`GAP-04/05/06`) | W22-S11 (`GAP-01/02/03`) | W22-S11/W23-S10/W27-S3 (`07..10`) |
| L12 | `kiana-session` (5.2→8.5+) | W21-S10 (`PM-04/05/06`) | W21-S10 (`01`) + W22-S12 (`03`) + W25-S6 (`02`) | W22-S12/W24-S3/W25-S6 (`07..11`) |
| L13 | `kiana-interactive` (5.8→8.6+) | W21-S11 (`PM-04/05/06/07`) | W21-S11 (`01`) + W22-S13 (`02/03`) | W22-S13 (`08..11`) |
| L13 | `kiana-rpc-print` (4.8→8.4+) | W21-S12 (`PM-05/06/07`) | W24-S4 (`PM-01/02/03/04`) | W24-S4/W26-S4/W27-S2 (`08..10`) |
| L14 | `kiana-coding-agent` (5.8→8.6+) | W21-S12 (`PM-05/06/07`) | W22-S14 (`PM-01/02/03/04`) | W22-S14/W24-S5/W25-S7/W27-S2 (`08..11`) |
| L15 | `kiana-host` (4.4→8.4+) | W21-S13 (`HOST-PM-07/08/09`) | Phase III `W19-S2` + W24-S6 (`01/02/03/04`) | W24-S6/W26-S4 (`05/06/10`) |
| L15 | `kiana-evals` (3.4→8.2+) | W21-S13 (`PM-05/06/07`) | Phase III `W19-S1` + W25-S8 (`01/02/03/04`) | W25-S8 (`08..10`) |

---

## 五、可执行发布门禁总表（G0–G5 · 22 场景）与 5 项开放假设证伪

| 门禁 | 场景清单 | 验收波次 | 科学证伪关联 |
|---|---|---|---|
| **G0 安全与耐久** | `SEC-01`, `SEC-02`, `SEC-03`, `DUR-01`, `DUR-02`, `DUR-03` | Gate 21（底线）→ Gate 22（Proxy）→ Gate 25（恢复预演） | — |
| **G1 体验急救与 CJK** | `UX-01`, `UX-02`, `UX-03`, `CJK-01` | Gate 21（`UX-02/03`）→ Gate 22（全量） | — |
| **G2 核心 Work 与 Context** | `SDK-01`, `ORCH-01`, `CTX-01`, `CTX-02`, `CTX-03` | Gate 22（`CTX-03`）→ Gate 24（`CTX-01`）→ Gate 25（全量） | `OQ-02`, `OQ-05` |
| **G3 差异化护城河** | `PTC-01`, `ACP-01`, `WORK-01`, `VER-01` | Gate 24（`PTC-01`, `ACP-01`）→ Gate 25（`WORK-01`, `VER-01`） | `OQ-03`, `OQ-04` |
| **G4 跨端与远端交付** | `DESK-01`, `REM-01` + 云主 PM / P2P / PWA / Hub 实测 | Gate 24（`DESK-01`）→ Gate 25（`REM-01`）→ Grand Gate IV | — |
| **G5 兼容性与科学证伪** | `COMP-01` + §12.3 三组对照实验 + 7 类终端冒烟矩阵 | Gate 25 → Grand Gate IV | **`OQ-01`**（真机实证） |
