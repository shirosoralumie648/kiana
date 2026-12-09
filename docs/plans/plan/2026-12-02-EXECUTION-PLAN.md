# Kiana 2026-12-02 精细化可执行排期与 8 并发 Codex 编排计划

> **生效日期**：2026-12-02（基于 `integration-hardening` 当前工作树；11-30 Code Review 绝大部分 P1/P2/P3 修复已在当前工作树中，900 格 eval 已停）  
> **参考历史实践**：沿用仓库已验证的 `codex exec -m gpt-6.2-sol -c model_reasoning_effort=ultra -s workspace-write --add-dir /data --add-dir /home/ctyun/.cache/sccache` 8 路并发派发与主控独立审查门模式（见 `~/.claude/projects/-home-ctyun-code-kiana/memory/codex-executes-claude-plans.md` 与 2026-11-29/30 Wave B/C/D 记录）。  
> **增量编译与零冲突策略（针对当前 320 个未提交改动 + `/data` 余量 56G 优化）**：
> - **为何不建 8 份独立 `CARGO_TARGET_DIR`**：历史 Wave B-4 曾为 8 个 worktree 各自建 `/data/cargo-target-wt1..wt8`，冷编译耗时长且易写满 `/data`（当前 `/data` 余量 56G，已有 31G 热缓存 `/data/cargo-target`），且工作树当前有 320 个未提交修复不能丢失。
> - **数学反链（Antichain）零冲突 8 并发**：每波选出 **2 路非 Rust 切片（Python/CI/Docs，零 Cargo 锁竞争）+ 6 路 Rust 切片**，并经脚本校验这 6 个 Rust crate 在全仓 37-crate 依赖 DAG 中构成**严格反链（两两之间无任何直接或传递依赖边）**！因此 8 个 worker 可直接在 `/home/ctyun/code/kiana` 共享已有 31G 热 `/data/cargo-target`，互不破坏编译、零合并冲突、零额外磁盘占用。
> - **统一增量构建环境（全员一致，防指纹抖动）**：所有 Rust worker 与主控统一使用 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4`，仅执行单 crate 增量 `cargo check -p <crate>` / `cargo nextest run -p <crate> --test-threads 4`（单次增检 2–6 秒，由 Cargo `.cargo-lock` 自动无损串行协调）。
> - **防污染约定**：不再向 `codex exec` 传 `--add-dir /home/ctyun/code/kiana/docs/plans`，避免 bwrap 在 `docs/plans/` 下残留空 `.git`/`.aws`/`.agents`/`.codex` 挂载桩目录。

---

## 一、全局波次与并发编排图

```mermaid
flowchart LR
    subgraph W1["Wave 1 · 8 路并发 (严格反链 · 零冲突 · 共享热增量缓存)"]
        W1S1["W1-S1 (非Rust): clippy.toml + check_architecture.py 棘轮 + CI"]
        W1S2["W1-S2 (非Rust): 6 份顶层文档 37-crate 对齐 + 清 docs/plans 空挂载桩"]
        W1S3["W1-S3 (kiana-ai): PM v2 M0 Anthropic 前缀缓存断点核验与加固"]
        W1S4["W1-S4 (kiana-chord): 删除 19 个空 TODO 骨架模块"]
        W1S5["W1-S5 (kiana-memory): 替换 entry.rs serde_json::to_string + 全 crate 审计"]
        W1S6["W1-S6 (kiana-tui): 纯结构拆解 alt_screen.rs (5113L)"]
        W1S7["W1-S7 (kiana-mcp): 纯结构拆解 client.rs (3489L)"]
        W1S8["W1-S8 (kiana-codemode): 纯结构拆解 runtime/vm.rs (2988L)"]
    end

    Gate1["主控审查门 1: 全量 Diff 审核 + 增量 nextest 回归 + --init-ratchet 锁定后拆分基线"]

    subgraph W2["Wave 2 · 8 路并发 (Phase 0 收口 + 核心巨石拆解)"]
        W2S1["W2-S1 (kiana-session): PM v2 M0 runner thinking_level + plan_artifacts 水位批量清理"]
        W2S2["W2-S2 (kiana-env-client): 消除重复 format_js_number"]
        W2S3["W2-S3 (kiana-builtin-extensions): 拆解 mcp/index.rs (5574L)"]
        W2S4["W2-S4 (kiana-desktop-core): 结构/WASM 可移植审计与收口"]
        W2S5["W2-S5 (kiana-sdk): 轻量边界与公开面核验"]
        W2S6["W2-S6 (desktop/ui 非根Rust): TS/a11y/隔离门禁核验"]
        W2S7["W2-S7 (docs 非Rust): docs 四象限整理 + 断链巡检"]
        W2S8["W2-S8 (kiana-mcp/oauth): 拆解 oauth/flow.rs (5079L)"]
    end

    Gate2["主控审查门 2: 全量 Diff 审核 + Phase 0 剩余项收口 (durable/json/telemetry/interactive/evals/coding-agent)"]

    subgraph W3["Wave 3 · 8 路并发 (Upper Tier 收口 + 核心大文件拆解 + kiana-work-core + PM v2 M1)"]
        W3A["kiana-interactive (LocalTimer + easter-egg + 2 serde) ∥ kiana-rpc-print (拆 rpc_mode.rs) ∥ kiana-session-core (拆 session_manager.rs) ∥ kiana-config (拆 settings/mod.rs) ∥ kiana-coding-agent (Args::offline + 拆 app.rs) ∥ kiana-durable (registry serde + 拆 scheduler.rs) ∥ kiana-evals (去重 format_js_number) ∥ kiana-json/telemetry 注释对齐"]
        W3B["独立纯可移植 kiana-work-core + PM v2 M1 极简主 PM / 两区 CLM workbench.md / peek_*"]
    end

    subgraph W4["Wave 4+ (云端移动端 + 遥测/账号/同步/免 SSH 远控)"]
        W4A["CLOUD-W5: 7-crate wasm32 解耦 + new-api/sub2api 整合 + kiana-worker + 移动端 PWA/官网"]
        W4B["CLOUD-W5.5: 四管道遥测(essential 默认) + OIDC/Ed25519 设备身份 + 零残留临时登录(--ephemeral)"]
        W4C["CLOUD-W6: 四层记忆/双层配置 + SharingPolicy + kiana-mesh 免 SSH 远控 + E2EE/本地策略天花板"]
    end

    W1 --> Gate1 --> W2 --> Gate2 --> W3 --> W4
```

---

## 二、Wave 1 切片明细（8 路立即并发执行）

> **依赖反链验证结论**：`{kiana-ai, kiana-chord, kiana-memory, kiana-tui, kiana-mcp, kiana-codemode}` 经传递闭包校验 **0 条直接或传递依赖边**；`W1-S1` 与 `W1-S2` 不修改任何 Rust 文件。8 路严格互不重叠。

| # | 切片 ID | 任务书 | 独占所有权范围 | 核心目标 |
|---|---|---|---|---|
| 1 | **W1-S1** | [W1-S1_task.md](../slices/W1-S1_task.md) | `clippy.toml`、`scripts/check_architecture.py`、`scripts/test_check_architecture.py`、`.config/arch-ratchet.json`、`.github/workflows/gate-check.yml` | 搭建编译期禁用 API 规则 + 平衡档体积棘轮（新文件 ≤600 prod LOC / 新函数 ≤120L / 内联测试 ≤150L，存量只缩不涨）+ DAG/重复符号/文档数字/脏目录自动门禁 + 升级 CI 门禁 |
| 2 | **W1-S2** | [W1-S2_task.md](../slices/W1-S2_task.md) | `CLAUDE.md`、`ARCHITECTURE.md`、`docs/{START_HERE,ARCHITECTURE_OVERVIEW,GLOSSARY,UNDERSTANDING_GUIDE}.md`、移除空目录 `docs/plans/{.git,.aws,.agents,.codex}` | 对齐 6 份顶层文档到真实 **37 crate** 与实际可执行目标清单（含 `kiana-host`），保留工作树已有本地修改；清理 4 个空 bwrap 挂载桩目录 |
| 3 | **W1-S3** | [W1-S3_task.md](../slices/W1-S3_task.md) | `crates/kiana-ai/src/api/anthropic_messages.rs` 及对应新增测试 | **PM v2 M0（Anthropic 缓存断点）**：核验并加固 `cache_control` 多轮前缀锚点（严格 ≤4 断点，不破坏既有单轮/短对话黄金测试），补齐多轮前缀缓存稳定性回归测试 |
| 4 | **W1-S4** | [W1-S4_task.md](../slices/W1-S4_task.md) | `crates/kiana-chord/src/lib.rs`、`crates/kiana-chord/src/delta/mod.rs`、删除 19 个空 TODO 骨架文件/目录 | 清理 `kiana-chord` 19 个空 TODO 占位模块（保留全部已实现模块与 `delta/pending.rs`、`output.rs` 已有本地改动） |
| 5 | **W1-S5** | [W1-S5_task.md](../slices/W1-S5_task.md) | `crates/kiana-memory/src/entry.rs`（及必要审计） | 替换 `entry.rs:658` 非测试 `serde_json::to_string` 为 `kiana_json::js_string::js_quote`，全 crate 审计零残留并补充确定性测试 |
| 6 | **W1-S6** | [W1-S6_task.md](../slices/W1-S6_task.md) | `crates/kiana-tui/src/alt_screen.rs` → `crates/kiana-tui/src/alt_screen/{mod,...}.rs` | **Phase 1 巨石拆解 #1**：纯结构拆解 5,113 行 `alt_screen.rs` 为职责清晰的目录子模块（新子模块尽量 ≤600 prod LOC，零逻辑改动、零公开路径破坏、零新增 warning） |
| 7 | **W1-S7** | [W1-S7_task.md](../slices/W1-S7_task.md) | `crates/kiana-mcp/src/client.rs` → `crates/kiana-mcp/src/client/{mod,...}.rs` | **Phase 1 巨石拆解 #2**：纯结构拆解 3,489 行 `client.rs` 为职责清晰的目录子模块（零逻辑改动、零公开路径破坏、零新增 warning） |
| 8 | **W1-S8** | [W1-S8_task.md](../slices/W1-S8_task.md) | `crates/kiana-codemode/src/runtime/vm.rs` → `crates/kiana-codemode/src/runtime/vm/{mod,...}.rs` | **Phase 1 巨石拆解 #3**：纯结构拆解 2,988 行 `runtime/vm.rs` 为职责清晰的目录子模块（保留该文件已有本地改动，零逻辑改动、零公开路径破坏、零新增 warning） |

---

## 三、标准派发命令（统一口径）

```bash
codex exec -m gpt-6.2-sol -c model_reasoning_effort=ultra \
  -s workspace-write --add-dir /data --add-dir /home/ctyun/.cache/sccache \
  -C /home/ctyun/code/kiana \
  -o docs/plans/slices/W1-SX_result.md \
  "请完整阅读并严格执行 docs/plans/slices/W1-SX_task.md 中的全部要求与验收命令，完成后将中文结果报告写入 docs/plans/slices/W1-SX_result.md。"
```

---

## 四、Wave 2 / Wave 3 预置清零清单（不遗漏任何 Phase 0 项）

- **Phase 0 剩余项（紧接 Gate 1 进入 Wave 2 / Wave 3）**：
  1. `kiana-session`：PM v2 M0 `subagent/runner.rs:239` `thinking_level` 继承 + `agent_session/plan_artifacts.rs:228-261` 高/低水位滞回批量清理（160K/60K）；
  2. `kiana-env-client` & `kiana-evals`：消除 2 处重复 `fn format_js_number`（分别复用 `kiana_json::js_num::to_radix_string(v, 10)` 与 `kiana_json::js_num::format_js_number`）+ 更新 `kiana-json/src/js_num.rs` 注释；
  3. `kiana-durable`：替换 `harness/registry.rs:401` 的 `serde_json::to_string` 为 `kiana_json::js_string::js_quote`；
  4. `kiana-interactive`：从 `easter_egg_3d.rs` 抽离 `LocalTimer` 到 `components/local_timer.rs` + 将 3,733L 彩蛋门控到可选 feature `easter-egg`（默认关）+ 替换 `export_import_share.rs:495` 与 `render_core/approval.rs:1249` 两处 `serde_json::to_string`；
  5. `kiana-json` & `kiana-telemetry`：修正 `MAX_DEPTH=512` 与 `CONTEXT_CARRIERS=4096` FIFO 淘汰两处过时注释；
  6. `kiana-coding-agent`：核查清理 `Args::offline` 死字段 + 拆解 `app.rs`（4,848L）。
- **Phase 1 核心大文件拆解队列**：`session_manager.rs` (7,485L)、`settings/mod.rs` (6,821L)、`mcp/index.rs` (5,574L)、`oauth/flow.rs` (5,079L)、`interactive_mode.rs` (4,917L)、`app.rs` (4,848L)、`rpc_mode.rs` (3,912L)、`scheduler.rs` (6,209L)、`loader/mod.rs` (9,458L)、`ui/mod.rs` (8,589L)。

---

## 五、主控审查门（每个 Wave 结束后必跑）

1. **越界与完整性检查**：核对 `git status --porcelain` 与 `git diff --name-only`，确认零越界、零丢失既有未提交修复、零 `.snap.new`、零 `Cargo.lock` 意外变更；
2. **核心语义人工 Diff 审核**：逐 hunk 审查逻辑改动（`W1-S3` Anthropic 缓存断点、`W1-S4` `kiana-chord` 清理、`W1-S5` `kiana-memory` 序列化、`W1-S1` 守卫规则与正则边界）；纯结构拆解（`W1-S6/S7/S8`）抽查模块边界、公开路径兼容与零警告；
3. **本机联合增量验证（绕开 Codex 沙箱 socket 限制）**：
   - 统一用 `CARGO_INCREMENTAL=1 RUSTC_WRAPPER= CARGO_TARGET_DIR=/data/cargo-target CARGO_BUILD_JOBS=4` 复跑全部受影响 crate 的 `cargo nextest run`（含本机 socket 测试）+ 下游 `cargo check`；
   - 运行 `python3 -m unittest discover -s scripts -p 'test_*.py' -v`；
   - 运行 `python3 scripts/check_architecture.py --init-ratchet` 锁定 Wave 1 拆分后的更低基线并复跑 `python3 scripts/check_architecture.py --check-ratchet --check-dag --check-docs`。


---

## 六、实际执行总账（Wave 1–8 全波完成 · 2026-12-02 收口）

所有计划切片已按数学 0 边反链并发编排完成、逐项独立复审并通过宿主机实跑验收，共完成 **46 个高质量切片**（含动态补位高价值大文件拆解与云端/移动端 E2E 联调）：

| 波次 | 覆盖范围与核心交付 | 独立审核与门禁结果 |
|---|---|---|
| **Wave 1 (8 切片)** | `clippy.toml` + `scripts/check_architecture.py` + CI、6 份顶层文档 37-crate 对齐、`kiana-ai` Anthropic ≤4 缓存断点加固、`kiana-chord` 清理 32 个空 TODO 骨架、`kiana-memory` 消除 `entry.rs` serde 违规、拆解 `alt_screen.rs`(5,113L) / `client.rs`(3,489L) / `runtime/vm.rs`(2,988L) | Gate 1 PASS（`kiana-ai` 145/145、`kiana-chord` 232+262、`kiana-mcp` 449/449、`kiana-codemode` 339/339） |
| **Wave 2 (8 切片)** | `kiana-durable` 替换 `registry.rs` serde + 拆 `scheduler.rs`(6,209L)、`kiana-config` 拆 `settings/mod.rs`(6,821L) + `cloud_sync.rs`、`kiana-mcp` 拆 `oauth/flow.rs`(5,079L)、`kiana-compaction` 120K/40K 滞回清理 + 拆 `compaction.rs`(2,905L)、`kiana-hooks` 拆 `runner.rs`(1,355L)、`kiana-sdk` 云端/身份/同步/远控 4 契约模块、`cloud/kiana-worker/`（Cloudflare Worker + DO + `new-api`/`sub2api` + MeshHub + 4 管道遥测）、`web/` 移动端 PWA | Gate 2 PASS（`cloud` + `web` 56/56、Rust 全量 nextest PASS） |
| **Wave 3 (8 切片)** | `kiana-session` PM v2 M0 收口（`thinking_level` 继承 + 滞回接线）+ PM v2 M1 引擎（`work_pm_v2/` 4 角色 + 两区 CLM `workbench.md` + 有界 `peek_*`）、`kiana-builtin-extensions` 删空 `worker.rs` + 拆 `mcp/index.rs`(5,574L)、`kiana-env-client` 去重 `format_js_number` + 拆 `ssh.rs`(2,992L)、`kiana-desktop-core` `mesh_bridge.rs`、`kiana-env` 拆 `watch.rs` & `pty.rs`（含 Windows MSVC 交叉校验）、`desktop/ui/` 云端/遥测双语状态面板、`docs/INDEX.md` + `docs/guide/cloud-mobile-and-mesh.md`、`scripts/check_wasm_portability.py` | Gate 3 PASS（72/72 Python 单测、`desktop/ui` 50/50 + `vite build` + 隔离/i18n 门禁、30 文档 0 断链） |
| **Wave 4 (5 切片)** | `kiana-telemetry` 四管道隐私分级（默认 `Essential`）+ PII 擦除 + 注释对齐、`kiana-memory` 四层记忆同步与防泄漏门禁 `sync_layers.rs`、`kiana-tui` 拆 `editor/mod.rs`(5,442L)、`kiana-codemode` 拆 `runtime/execution.rs`(1,975L)、`kiana-env` 拆 `main.rs`(1,149L) + Windows MSVC 交叉校验 | Gate 4 PASS（`kiana-telemetry` + `kiana-json` 宿主机全绿） |
| **Wave 5 (2 切片)** | `kiana-ai` 清零 `stream.rs` DAG 重复、`libc` 移入 `not(target_arch="wasm32")` 达成 **7/7 WASM 严格全绿**、新增 `api/upstream_gateway.rs`（`new-api`/`sub2api`）、拆 `utils/validation.rs`(6,054L)；`kiana-chord` 拆 `schema.rs`(5,749L) | Gate 5 PASS（WASM 7/7、`kiana-ai` 41/41、`kiana-chord` 232/232） |
| **Wave 6 (3 切片)** | `kiana-session-core` 拆 `session_manager.rs`(7,485L)、`kiana-permissions` 拆 `policy.rs`(4,151L)、`kiana-env-client` 拆 `remote_env.rs`(2,842L) | Gate 6 PASS（367/367 + 280/280 + 70/70+19/19，宿主机 259/259 库测试全绿） |
| **Wave 7 (15 切片：主路径 5 + 动态补位 10)** | 主路径：`kiana-compaction` 拆 `pruning.rs`(1,280L)、`kiana-extensions` 拆 `loader/mod.rs`(9,458L) 与 `ui/mod.rs`(8,589L)、`kiana-interactive` 抽离 `LocalTimer` + `easter-egg` 可选 feature 门控 + **清零全仓最后 2 处 `serde_json::to_string`** + 拆 `interactive_mode.rs`(4,917L)、`kiana-rpc-print` 拆 `rpc_mode.rs`(3,912L) + CLOUD-W6 `mesh_client`；动态 0 边补位：拆解 `kiana-durable/{types,session/session}`、`kiana-mcp/{protocol_types,streamable_http}`、`kiana-export/index`、`kiana-memory/{store,extract}`、`kiana-hooks/config`、`kiana-env/{exec,fs}` 及 `cloud/kiana-worker` + `web` 全链路 E2E 69/69 | Gate 7A/7C PASS（`kiana-hooks` + `kiana-mcp` 571/571 + 30/30、`kiana-rpc-print` 67/67、`kiana-interactive` 双构建全绿、`cloud`+`web` 69/69） |
| **Wave 8 (3 切片)** | `kiana-coding-agent` 删空 `source_resolver.rs`（**`--check-hygiene` 全绿**）、收口 `Args::offline`、落地 `--ephemeral` 零残留临时登录（`write_volatile` 擦零 + 磁盘 0 变更测试）与 `kiana connect` 免 SSH 远控 CLI、拆 `app.rs`(4,848L)；`kiana-evals` 清零最后 1 处 `format_js_number`（**`--check-dag` 全绿**）+ 新增 `pm_v2_ablation.rs`；升级 `.github/workflows/gate-check.yml` 强制执行 **5/5 架构门禁 + 7/7 严格 WASM 门禁** | Gate 8A + Final Grand Gate PASS（**5/5 架构门禁全绿 + 7/7 WASM 全绿**） |

---

## 七、Phase II 执行总账（Wave 9–13 + Grand Gate II 全绿收口 · 2026-12-02）

在 Phase I（46 切片）之后，继续按 0 边 DAG 并发编排推进 **19 个 Phase II 切片 + 全仓 37 crate Clippy 零警告收口**，全部经独立代码审计与宿主机真 TCP/E2E 实测通过：

| 波次 | 覆盖范围与核心交付 | 独立审核与门禁结果 |
|---|---|---|
| **Wave 9 (8 切片)** | `kiana-ai` 拆 `bedrock_converse_stream.rs`(5,222L→19 模块) + Clippy 0；`kiana-sandbox` Clippy/Rustdoc/Windows 0；`kiana-tui` 拆 `tui.rs`(4,736L→14 模块) + Clippy 0；`kiana-env` 拆 `sys/windows.rs`(840L→6 模块，全 crate 0 文件 >600L) + Clippy 0；`kiana-memory` 落地四层记忆同步引擎 `sync_engine.rs`(450L) + 13 测；`kiana-chord` 拆 `delta/index.rs`(1,721L→8 模块) + Clippy 0；`cloud/kiana-worker/` 落地 IM 审批机器人（飞书/钉钉/Telegram/Slack HMAC-SHA256 + 防重放）与 RFC 8628 设备码 + `new-api`/`sub2api` 限时令牌；`web/` 落地 MCP/Skill 官方目录 + 设备配对 + IM 渠道治理 UI | Gate 9 PASS（宿主机实跑 Bedrock 35/35、Landlock 112/112、`kiana-tui` 1,439/1,439、`kiana-memory` 103/103、`kiana-chord` 232+262） |
| **Wave 10 (5 切片 + 1 直接修复)** | `kiana-core` 拆 `frontmatter.rs`(4,160L) + Clippy 0；`kiana-config` 落地双层配置同步引擎 `config_sync_engine.rs`(372L，`trust.json` 严格排除 + CAS 合并与回滚) + 11 测；`kiana-permissions` 拆 `command.rs`(4,115L) + Clippy/Rustdoc 0；`kiana-durable` 拆 `storage_conformance.rs`(4,187L) + Clippy 0；`kiana-mcp` 拆 `oauth/provider.rs`(2,165L) + Clippy 0；直接清零 `kiana-session-core` 唯一 Clippy 告警 | Gate 10 PASS（宿主机实跑 Wiremock 113/113、HTTP 超时 145/145、`permissions` 280/280、`durable` 181+77、OAuth 117/117） |
| **Wave 11 (4 切片)** | `W11-P1` Cloud Worker 新增 `GET/PUT /api/im/channels` & `GET /api/auth/device/sessions` 并与 Web 联调 105/105 PASS；`W11-S1` `kiana-session` PM v2 **M2a `MemoAgent`** (`memo.rs` 250L，哈希漂移物理撤出 `[EVICTED_STALE]` + 污点透传 + 800 token 展开上限) + **M2b `DecisionGate`** (`decision_gate.rs` 480L，私有密封 `calibration::Jev` + $\alpha \le 1\%$ 删失感知在线共形校准)；`W11-S2` PM v2 **M2c `Sub-PM`** (`sub_pm.rs` 417L，深度 ≤2 + 写域互斥 + 静/动态契约门控 + 组合验收) + **M3 `Always-On` & `SkillCard`** (`always_on.rs` 162L L0/L1/L2 冷却去重 + `skill_card.rs` 448L 零自由文本五重防投毒) + 清零 `kiana-session` 17 处 lib Clippy；`W11-S3` `kiana-desktop-core` `sync_status.rs`(296L) + Clippy/Rustdoc 0 | Gate 11 PASS（`kiana-session` 35/35 + Clippy 0、`desktop-core` 37/37 + Clippy/Rustdoc 0、`kiana-extensions`/`kiana-env-client`/`kiana-compaction` Clippy 0、5/5 + 7/7） |
| **Wave 12 (2 切片)** | `W12-S1` `kiana-rpc-print` 真实出站 WSS Mesh 帧收发主循环 `mesh_client/live_loop.rs`(439L，握手/心跳/退避重连/天花板拦截/Step-Up 一次性 nonce/优雅排空) + `mesh_live_e2e.rs` + Clippy/Rustdoc 0；`W12-S2` `kiana-interactive` 清零 default 与 `--features easter-egg` 双构建 Clippy 与 9 处既有 Rustdoc 断链 | Gate 12 PASS（宿主机真 TCP WebSocket E2E 17/17 PASS、`kiana-interactive` 158/158 + 双构建 Clippy/Rustdoc 0、架构 5/5） |
| **Wave 13 (2 切片 + 残余收口)** | `W13-S1` `kiana-coding-agent` 接通实时 `kiana connect`（Linux `openat2(RESOLVE_BENEATH\|RESOLVE_NO_SYMLINKS\|RESOLVE_NO_XDEV)` + `nlink==1`、Windows `FILE_FLAG_OPEN_REPARSE_POINT`、`--token-env` 内存凭据）+ `kiana sync` (`sync_cli.rs` 319L) + `device_auth_cli.rs`(260L，`Drop` `write_volatile` 擦零 + `EphemeralSessionGuard` 零落盘) + Clippy 0；`W13-S2` `kiana-evals` 扩展 `pm_v2_ablation.rs`(297L) 至 M0→M1→M2a→M2b→M2c→M3 全 7 档消融与精确整数 ≤1% 误切率/零投毒晋升门禁 + 清零 5 处 Clippy；清零 `kiana-resources` 最后 15 处 Clippy 并确认 `kiana-host` Clippy 0 | **Grand Gate II 100% PASS**：全仓 **37/37 crate** `cargo clippy --workspace --lib --bins -- -D warnings` 退出 `0`、`cargo check --workspace --all-targets` & `easter-egg` & Windows MSVC 全绿、宿主机 `KIANA_REQUIRE_MESH_TCP_TEST=1` 187/187 + `mesh_live_e2e` 17/17 + PM v2 35/35 + `evals` 144/144 + Cloud/Web 105/105 + `desktop/ui` 50/50 + Python 72/72 + 架构 **5/5** + WASM **7/7** |
