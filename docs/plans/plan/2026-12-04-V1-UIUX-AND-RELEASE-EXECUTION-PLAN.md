# Kiana v1.0 施工切片总表（止血基线 + 动态模型/真 Ultra + Agent 集群工作流 + 全功能 IDE/TUI + 发布工程）

> **编制日期**：2026-12-04（2026-12-06 增量修订：补入 `AF-S4` 主会话 7 层 Prompt 切换/输出语言闭环/摘要工艺与缓存归因快赢，以及 v1.1 参考 `billion-context` 的原生模型驱动分层增量折叠规划）  
> **权威上位文档**：[项目总计划与进度总账](../PROJECT-MASTER-PLAN.md) · [UI/UX、全功能 IDE 与 TUI 同构规格（v1.0）](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md) · [动态模型、真 Ultra、Agent 集群工作流与分层提示词规格（v1.0）](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md) · [版本发布切分与工程治理规范（v1.0 / v1.1 / v2.0）](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)。  
> **定位**：把 `v1.0` 发布边界内所有**新增与收口工作**（`R0/R1a` 基线止血、`M0` 动态模型与真 Ultra、`AF` Agent 动态集群/工作流 + Work 调用统一 + 7 层提示词与摘要/缓存快赢、`U0–U4` Desktop IDE 与 TUI 换壳、`REL-S1..S4` 公司级 CI/QA/诊断/签名发布）拆解为**零文件写冲突、带精确可写路径与可判定验收命令的直接派工切片**。既有的核心后端切片（`R1b`/`R1c`/`R2`/`R4a` 中的非旧 UI 切片）继续沿用 [Phase IV 施工总计划](2026-12-03-PRD-V2-MASTER-EXECUTION-PLAN.md) 原 `W*` 编号，不重号。

---

## 一、v1.0 关键路径与零冲突并发编排图

```mermaid
flowchart LR
    subgraph B0["Batch 0 · 止血与基线切点"]
        R0S1["R0-S1\n3个在途脏crate盘点\n(durable/core/mcp)"]
        R0S2["R0-S2\n其余24缺结果与33报告\n实盘对账"]
        R1aS1["R1a-S1\n解ResultObject E0063\n恢复全仓编译+基线切点"]
        R0S1 --> R1aS1
        R0S2 --> R1aS1
    end

    subgraph B1["Batch 1 · 契约冻结与 Desktop 搬壳真可用 (U0–U1)"]
        U0S1["U0-S1\n冻结Daemon IDE/LSP\nSchema+Islands Token"]
        U1S1["U1-S1\nkiana-host HTTP/WS\n+workspace/git/pty\n+Tauri CSP握手"]
        U1S2["U1-S2 (纯前端并行)\n搬运OpenCode MIT壳\n+Islands主题+7组件Lab"]
        U1S3["U1-S3\n接通KianaDaemonClient\n+透明驾驶舱+Diff/终端\n真连可用闭环"]
        U0S1 --> U1S1
        R1aS1 --> U1S1
        U0S1 --> U1S2
        U1S1 --> U1S3
        U1S2 --> U1S3
    end

    subgraph B2["Batch 2 · Desktop JetBrains 全功能 IDE (U2)"]
        U2S1["U2-S1\n共享kiana-lsp WS桥\n+rg搜索替换+真Hunk撤销\n+FileTouch/ContextXRay"]
        U2S2["U2-S2\nMonaco多标签分屏\n+LSP语义+冲突状态机\n+Agent Gutter"]
        U2S3["U2-S3\nSearch Everywhere\n+Git/Blame+Context X-Ray\n+四层验收+双键位"]
        U1S3 --> U2S1
        U2S1 --> U2S2
        U2S1 --> U2S3
    end

    subgraph B3["Batch 3 · TUI 同构换壳与历史减负 (U3)"]
        U3S1["U3-S1\nkiana-theme可选Token\n+Islands/OpenCode主题"]
        U3S2["U3-S2\nkiana-interactive\nPulse/ExecCell/思路卡\n+右侧栏+BottomPane"]
        U3S3["U3-S3\n退役700KB巨石与彩蛋\n+7类终端实机回归"]
        U0S1 --> U3S1
        R1aS1 --> U3S1
        U3S1 --> U3S2
        U3S2 --> U3S3
    end

    subgraph B1B["Batch 1B · 动态模型层与真 Ultra (M0)"]
        M0S1["M0-S1\n三层动态模型合并\n+增量Patch逐条容错\n+解除Xhigh/Max塌陷"]
        M0S2["M0-S2\n/v1/models动态发现\n+Preflight体检\n+Desktop/TUI可视化管理"]
        R1aS1 --> M0S1
        M0S1 --> M0S2
        U1S1 --> M0S2
    end

    subgraph B2B["Batch 2B · Agent 动态集群/工作流 + Work 调用统一 + 7 层提示词 (AF)"]
        AFS1["AF-S1\n7层KV-Cache提示词架构\n+4模式基座+双层锁Charter"]
        AFS2["AF-S2\nAgent动态角色库+Orca集群\n+运行期可编辑工作流DAG"]
        AFS3["AF-S3\nWork统一调用Agent底座\n+PMP变更控制+Ultra-Work\n+透明驾驶舱集群树接线"]
        AFS4["AF-S4\n主会话7层切换+输出语言闭环\n+摘要防复燃/保源语\n+Context X-Ray缓存归因&i18n"]
        M0S1 --> AFS1
        AFS1 --> AFS2
        AFS2 --> AFS3
        U1S3 --> AFS3
        AFS3 --> AFS4
        U2S3 --> AFS4
        U3S2 --> AFS4
    end

    subgraph B4["Batch 4 · 公司级 CI/QA/诊断与签名发布 (U4 + REL)"]
        RELS1["REL-S1\n升级gate-check.yml\n+audit/deny+全仓Clippy"]
        RELS2["REL-S2\ndoctor --bundle脱敏诊断\n+CHANGELOG/协作标配"]
        RELS3["REL-S3 (U4)\n断连Resync+Playwright E2E\n+视觉回归+大仓压测"]
        RELS4["REL-S4 (U4)\nrelease.yml补Desktop/host\n+三平台签名/SBOM/回滚"]
        R1aS1 --> RELS1
        R1aS1 --> RELS2
        U2S2 --> RELS3
        U2S3 --> RELS3
        U3S3 --> RELS3
        AFS4 --> RELS3
        M0S2 --> RELS3
        RELS1 --> RELS4
        RELS2 --> RELS4
        RELS3 --> RELS4
    end

    CORE["并行主线: R1b/R1c → R2 → R4a\n(核心安全/耐久/编码/Work双层验收)"]
    R1aS1 --> CORE
    CORE --> RELS3
    RELS4 --> V1["v1.0 Go/No-Go 正式发布"]
```

> **立刻可 4 路并行零冲突启动的首批切片**：`R0-S1`（仅改 `kiana-durable`/`kiana-core`/`kiana-mcp`）∥ `R0-S2`（只读对账 + 台账更新）∥ `U0-S1`（仅写协议 Schema 与主题 JSON）∥ `U1-S2`（独立目录 `desktop/ui/` 前端搬壳，零 Cargo 锁冲突）。

---

## 二、Batch 0：基线止血与脏树切点（`R0` + `R1a`）

| 切片 ID | 依赖 | 精确可写路径（严格防冲突） | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **R0-S1** | 无 | `crates/kiana-durable/**`、`crates/kiana-core/**`、`crates/kiana-mcp/**`、`docs/plans/slices/W20-S15_result.md`、`W20-S16a_result.md`、`W23-S3_result.md` | 核对 3 个在途脏 crate（111 个任务后改动文件）：① `kiana-durable` 按原审计含义校准 `PM-DUR-04`（文案）/`05`（Safe 重放）/`06`（`fsync: true`）并补齐结果报告；② `kiana-core` 核验 `W20-S16a` 14 处改动并补齐报告；③ `kiana-mcp` 核验 `W23-S3` 52 处改动并**清零其 10 处 `check_architecture.py --check-ratchet` 违规**，补齐报告。 | 三个 crate 各自 `cargo clippy --all-targets -- -D warnings` + `cargo nextest run` 退出 0；`check_architecture.py --check-ratchet --check-serde` 退出 0。 |
| **R0-S2** | 无 | `docs/plans/PROJECT-EXECUTION-LEDGER.md`、`docs/plans/PROJECT-REQUIREMENTS-LEDGER.md`、`docs/plans/PROJECT-MASTER-PLAN.md`（仅状态回填） | 对账其余 24 项缺结果任务与 33 份 Phase IV 报告、记录当前双仓（`kiana` + `../kiana-cloud`）HEAD+dirty 摘要与工具链/锁文件指纹；标出哪些旧 UI 补丁切片正式转交 `U1–U3`。 | 形成完整只读对账快照，27 项缺结果全部明确归类（已落地补报告 / 尚未动工 / 已由 U1–U3 取代）。 |
| **R1a-S1** | `R0-S1`, `R0-S2` | `crates/kiana-rpc-print/**`、`crates/kiana-coding-agent/**`、`crates/kiana-headless-protocol/**`（仅兼容修补） | ① 补齐宿主两处 `ResultObject` 字面量消除 `W24-S1` 引入的 `E0063` 编译断裂；② 确认旧 golden 与旧客户端兼容；③ **产出面向用户的双仓里程碑 commit 切点清单**（待用户授权后固化干净 Git 基线并开启主干 PR 纪律）。 | `cargo check --workspace --all-targets` 退出 0；`kiana-headless-protocol` / `kiana-rpc-print` / `kiana-sdk` 回归全绿；旧协议 golden 逐字节通过。 |

---

## 三、Batch 1：协议冻结与 Desktop OpenCode 搬壳真可用（`U0`–`U1`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **U0-S1** | 无 | `protocol/ide-local-v1.schema.json`、`protocol/manifest.json`（只增不破）、`docs/specs/KIANA_UIUX_IDE_TUI_SPEC.md`、`NOTICE` | ① 按 [UI/UX 规格 §12](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md#12-工程细则local-daemon-httpws-协议与透明事件精确契约) 冻结 Local Daemon IDE+Agent HTTP/WS Schema 与 `cockpit.{exec_cell,decision,file_touch,context_xray}` 事件结构、带 `anchors` 的 `steer` 载荷；② 冻结 `kiana-islands.json` Dark/Light 主题 Token；③ 在根 `NOTICE` 补全 OpenCode（MIT）、Monaco（MIT）、`@pierre/diffs`、`ghostty-web` 归属。 | JSON Schema 校验通过；`check_architecture.py --check-docs` 通过；协议版本向后兼容检查无破坏。 |
| **U1-S1** | `U0-S1`, `R1a-S1` | `crates/kiana-host/**`、`crates/kiana-rpc-print/src/daemon/**`、`crates/kiana-desktop-core/**`、`desktop/src-tauri/**` | ① `kiana-host` 新增 `--protocol http --listen 127.0.0.1:0 --token-env KIANA_HOST_TOKEN --print-ready-json`（保留原 `--protocol wp21` / `acp`）；② 扩展本地回环 HTTP+WS Daemon：`/api/v1/spaces`、`tree`/`file(GET/PUT+ETag)`/`file-ops`、`git/status\|diff`、PTY `terminals` WS 及 `cockpit.exec_cell`/`decision` 基础事件投影；③ 更新 `desktop/src-tauri` 侧边栏拉起与 `get_daemon_endpoint` 命令及 `tauri.conf.json` 回环 CSP（仅放行 `127.0.0.1:*`）。 | `cargo test -p kiana-host -p kiana-rpc-print -p kiana-desktop-core` 全绿；`cargo check --manifest-path desktop/src-tauri/Cargo.toml` 退出 0；`check_desktop_isolation.py` 退出 0；真实启动 `kiana-host --protocol http` 打印合法握手 JSON 且 `/healthz` + `/events/ticket` + `WS /events` 通过。 |
| **U1-S2** | `U0-S1` | `desktop/ui/**`（独立前端工程，零 Rust 改动） | ① 按 [UI/UX 规格 §11](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md#11-工程细则opencode-mit-逐包搬运映射与依赖边界) 将 `reference_project/opencode`（MIT）的 `packages/ui`、`packages/session-ui` 与精选壳层搬入 `desktop/ui/`（SolidJS + Tailwind v4 + `@pierre/diffs` + `@pierre/trees` + `ghostty-web`）；② 彻底清零 OpenCode 品牌/Sentry/外部域名；③ 落地 `kiana-islands.json` Dark/Light 主题、JetBrains 四边 Tool Strip 骨架、双语 `src/i18n/{en,zh-CN}.json`；④ 为 7 大透明驾驶舱组件建 `.lab.tsx` 6 态隔离画布（亮/暗/长中文/窄屏/空态/报错态）。 | `(cd desktop/ui && npm run build && npm test)` 退出 0；`check_i18n_catalog.py` 退出 0；品牌扫描 0 处 `opencode.ai`/`@opencode/`/`sentry` 残留；7 组件 6 态画布无布局溢出。 |
| **U1-S3** | `U1-S1`, `U1-S2` | `desktop/ui/src/{api,state,cockpit,ide}/**`、`desktop/ui/tests/**` | ① 实现 `KianaDaemonClient`（兼容 Tauri `get_daemon_endpoint` 与浏览器 `VITE_KIANA_DAEMON_URL`，支持 `/events/ticket` 与 `last_seq` 补洞）；② 首屏改为“选目录直接对话 + 零退出模型向导”，彻底消灭 `Choose or create Work` 拦路与 `seq 0` 假死；③ 接通真实后端的 **Mission Pulse Bar、Plan 抽屉、`ExecCell` 折叠流、思路/决策卡 + 行内纠偏、`@pierre/diffs` Diff 审查、`ghostty-web` 终端、内联审批卡**。 | 浏览器 `vite dev` 与 Tauri 双入口真连 `kiana-host`：选目录 → 发消息 → 实时流式输出/折叠探索/思路卡/Diff/终端/审批全跑通；满足 `UI-01/02/03/06/11` 核心项。 |

---

## 三（续）、Batch 1B：动态可配置模型层与真 Ultra（`M0`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **M0-S1** | `R1a-S1` | `crates/kiana-ai/src/api/simple_options.rs`、`crates/kiana-ai/src/models/thinking.rs`、`crates/kiana-ai/src/api/{anthropic_messages,openai_responses,openai_completions,google_generative_ai,google_shared}.rs`、`crates/kiana-config/src/models/{config_file,composer,registry,runtime}.rs` | ① 按 [动态模型与工作流规格 §2](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md#2-模块-a动态可配置模型层与真-ultra告别写死与塌陷) 把编译期 `data/*.json` 降级为离线种子，落地三层动态合并（种子 ← 发现缓存 ← `models.json`/`models.d/*.json` 增量 Patch 覆写）；② `config_file.rs` 改为**逐条容错**（单条坏配置仅告警不清空有效条目）并保留 `extraBody`；③ **彻底修复 Ultra / Thinking**：删除 `clamp_reasoning` 把 `Xhigh`/`Max` 压回 `High` 的硬编码，补齐六档独立预算与原生参数映射，`clamp_thinking_level_with_info` 改为保守向下钳制并返回 `{requested, effective, clamped}`。 | `cargo nextest run -p kiana-ai -p kiana-config` 全绿；`MAW-01` 与 `MAW-03` 线缆抓包与增量 Patch 回归 PASS（`high`/`xhigh`/`max` 严格递增、零静默升档）。 |
| **M0-S2** | `M0-S1`, `U1-S1` | `crates/kiana-config/src/models/remote_catalog.rs`、`crates/kiana-host/src/ide/models_api.rs`、`desktop/ui/src/ide/settings/ModelsSettings.tsx`、`crates/kiana-interactive/src/cockpit/model_manager.rs` | ① 实现任意 OpenAI-compatible / 本地引擎（Ollama/LM Studio/vLLM）/ `new-api` 网关一键 `/v1/models` 动态发现与 ETag 缓存；② 在 Local Daemon 暴露 `/api/v1/models`、`/api/v1/providers/:id` CRUD、`discover` 与 `preflight` 实测端点（测试连通/工具调用/思考档位）；③ 在 Desktop Settings 与 TUI `/model` 落地可视化模型/Provider/Thinking 预算管理与真实档位回显（`requested → effective`）。 | `MAW-02` 实机通过：对本地或自定义网关刷新拉取模型、在 UI/TUI 编辑参数与预算、Preflight 实测通过且无需重编译。 |

---

## 四、Batch 2：Desktop JetBrains 全功能 IDE（`U2`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **U2-S1** | `U1-S1` | `crates/kiana-host/src/ide/**`、`crates/kiana-rpc-print/src/daemon/**`、`crates/kiana-session/src/**`（投影只增不破） | ① 在 Local Daemon 接入**共享 `kiana-lsp` WebSocket JSON-RPC 桥**（复用 `LspManager` 进程池，绝不重复起第二套 Language Server）；② 落地 `rg` 全仓搜索与带 `undo_token` 的原子替换端点；③ 落地真实工作区 `git/hunk`（accept/revert/stage + 10 步 `git/undo` 栈）、`git/blame`、`git/commit`（过 Secret Shield）；④ 补齐 `FileTouchIndex`（读/改行范围与归属 `decision_id`）及 `ContextXRay` 分桶明细与记忆排除/Pin 接口。 | Rust 集成测试覆验证：共享 `rust-analyzer` 跳转/诊断/重命名、ETag 409 冲突保护、真实 Hunk 落盘与撤回、越界路径 403 拒绝、`FileTouchIndex` 与 `ContextXRay` 实时事件推送。 |
| **U2-S2** | `U1-S3`, `U2-S1` | `desktop/ui/src/ide/editor/**`、`desktop/ui/src/api/lspBridge.ts`、`desktop/ui/src/state/editorStore.ts`、`desktop/ui/src/ide/panels/{ProblemsVerifyPanel,StructurePanel}.tsx` | ① 集成 **Monaco Editor**（多标签/Pin/拖拽横纵分屏/多光标/折叠/Sticky Scroll/面包屑）；② 接通 `lspBridge.ts`（补全、Hover、`F12` 跳定义/类型/实现、Find Usages、`Shift+F6` 语义重命名、`Alt+Enter` Quick Fix、`Alt+7` Structure、`Alt+6` Problems）；③ 实现 [§13.2 ETag 并发保存冲突状态机](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md#132-人机并发编辑保存冲突状态机)（无冲突热刷新，有本地未保存冲突弹三向合并条）；④ 实现 **Agent Gutter 足迹高亮**（悬浮气泡含修改步/理由/撤销/批注）与选中代码 `Cmd+L`/`Cmd+I` 快捷操作。 | 真实 Rust/TS 仓内实测 `UI-04` 与 `UI-05` 编辑器侧全绿：跳转、悬停、重命名、Problems 点击“交给 Kiana 修复”、人机并发保存冲突保护与 Gutter 足迹全部实机验证。 |
| **U2-S3** | `U1-S3`, `U2-S1` | `desktop/ui/src/ide/search/**`、`desktop/ui/src/ide/panels/ChangesDiffPanel.tsx`、`desktop/ui/src/cockpit/{FourLayerAcceptance,ContextXRayPanel}.tsx`、`desktop/ui/src/state/keymapStore.ts` | ① 落地 **`Shift×2` Search Everywhere**（`All`/`Files`/`Symbols` via `workspace_symbols_all`/`Works`/`Actions`/`Settings`）；② 落地 `Cmd+Shift+F/R` 全仓查找替换预览窗；③ 落地 JetBrains 级 Local Changes（按 Work/Changelist 分组）、`@pierre/diffs` 真实 Hunk 留拒 + Toast Undo + 批量行内批注打包回传、Git Blame Gutter 与文件历史；④ 落地 **四层验收面板（严守 `Submitted ≠ Accepted`）** 与 **Context X-Ray**（排除过期记忆/Pin 文件/触发 `/compact`·`/handoff`）；⑤ 落地 **JetBrains（默认）+ VS Code 双键位预设**与三套布局切换（`Cmd+Shift+1/2/3`）。 | `(cd desktop/ui && npm run build && npm test)` 全绿；真实仓库跑通 `UI-04/05/07` 全部条款。 |

---

## 四（续）、Batch 2B：Agent 动态集群/工作流 + Work 调用统一 + PMP `RoleCharter` + 7 层提示词（`AF`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **AF-S1** | `M0-S1` | `crates/kiana-resources/src/system_prompt.rs`、`crates/kiana-resources/src/agents/**`、`crates/kiana-session/src/role_charter.rs`、`crates/kiana-session/src/work_pm_v2/roles.rs` | ① 按 [规格 §5](../../specs/KIANA_MODELS_AGENTS_WORKFLOW_PROMPT_SPEC.md#5-模块-d7-层-kv-cache-友好系统提示词架构与完整模板) 扩展 `system_prompt.rs` 的 7 层 `DYNAMIC_BOUNDARY` 分段（`mode_contract` / `truth_and_cockpit` / `tools` 静态前缀 + `role_template` / `role_charter` / `workflow_node` / `project_context` / `skills` 动态区）；② 落地 5 套互斥基座模板（`agent_precision`、`work_master_pm`、`work_sub_pm`、`independent_verifier` 锁定内核、`truth_and_cockpit`）；③ 实现 6 字段结构化 `RoleCharter`（≤ 400 tokens 硬帽 + 权限/写域子集收窄校验 + 禁削弱 Verifier 准则）。 | `cargo nextest run -p kiana-resources -p kiana-session` 全绿；`MAW-09`（越权 Charter 100% 拦截）与 `MAW-10`（5 轮 `DYNAMIC_BOUNDARY` 以上前缀字节哈希 100% 稳定）通过。 |
| **AF-S2** | `AF-S1` | `crates/kiana-session/src/fleet/**`、`crates/kiana-session/src/workflow/**`、`crates/kiana-durable/src/workflow_checkpoint.rs` | ① 落地动态可编辑角色库：扫描内置 4 模板 + `~/.kiana/agents/*.md` + `.kiana/agents/*.md`（兼容 `.claude/agents/*.md`），支持运行期热重载；② 融合 Codex + Claude Code + `stablyai/orca`（MIT）落地 Agent Fleet 原语（`fleet.{spawn,list,inspect,read,send,steer,patch,handoff,pause,resume,cancel}` + Worktree 隔离 + 共享任务板 `tasks.*` + 有界结构化邮箱）；③ 落地运行期动态可编辑 Workflow DAG 引擎（`.kiana/workflows/*.yaml`，6 类节点 `agent`/`fleet`/`command`/`router`/`human_gate`/`loop` + `patch_live` 热改图升 `graph_revision` + 基于 `kiana-durable` 检查点的 `replay_node` 局部重跑）。 | `MAW-05`、`MAW-06`（3 异构子代理 Worktree 并发 + 实时 steer/patch/handoff/cancel）、`MAW-07`（暂停热插节点 + 失败局部重跑不重跑已通过节点）全部实测 PASS。 |
| **AF-S3** | `AF-S2`, `U1-S3` | `crates/kiana-session/src/work_pm_v2/**`、`crates/kiana-host/src/ide/fleet_api.rs`、`desktop/ui/src/cockpit/{FleetTreePanel,RoleCharterEditor,WorkflowStepsPanel}.tsx` | ① 统一 **Work 模式调用 Agent 模式**：清除 Work 侧重复子代理执行逻辑，Master PM / Sub-PM 全量通过共享 `fleet.*`/`workflow.*` 派工；② 落地 PMP 五大过程组闭环（含 Sub-PM 对冻结接口的 Change Request 变更控制与 Work 专属 **Ultra-Work 复合深度策略**）；③ 接通 Local Daemon `/api/v1/{agents,fleet,workflows,charters}` 与 `fleet.tree_updated` / `workflow.node_updated` / `charter.issued` 事件；④ Desktop 落地角色表单编辑、Orca 风格层级集群监控树、YAML/步骤热编辑与 Context X-Ray 7 层 System Prompt 白盒透视。 | `MAW-04`、`MAW-08`、`MAW-11`、`MAW-12` 全绿；Desktop 可实时看到子代理树（模型/档位/工具/Token/审批）并直接热编辑 `RoleCharter` 与工作流步骤。 |
| **AF-S4** | `AF-S3`, `U2-S3`, `U3-S2` | `crates/kiana-resources/src/system_prompt/{language,layered,templates}.rs`、`crates/kiana-session/src/agent_session/{tool_loadout,tool_registry}.rs`、`crates/kiana-session/src/work_pm_v2/roles.rs`、`crates/kiana-session/src/fleet/session_executor.rs`、`crates/kiana-compaction/src/{structured_summary,compaction/summary}.rs`、`crates/kiana-host/src/ide/**`、`desktop/ui/src/cockpit/ContextXRayPanel.tsx`、`desktop/ui/src/i18n/{en,zh-CN}.json`、`crates/kiana-interactive/src/cockpit/**` | ① **主会话切换与输出语言闭环**：默认单 Agent 主会话切换至 `build_layered_system_prompt(PromptMode::AgentPrecision, ...)`（保留旧入口兼容）；系统提示词正文坚守英文单一真源，在 `language.rs` 补齐默认 `auto`（跟随用户输入语言，代码/路径/协议状态字 `Submitted`/`Passed`/`SpecTestConflict` 保持原样）；在 `layered.rs` 显式将 `output_language` 置于 `DYNAMIC_BOUNDARY` 之下（零缓存前缀破坏），并透传给 Work Master PM / Sub-PM 与 Fleet 子代理；② **吸收 `billion-context` 摘要工艺快赢**（独立 Rust 实现进 `kiana-compaction`）：防旧指令复燃标注（`TASK AS OF THIS BLOCK` 历史快照 + 原话引用须带锚点）、未完成目标跨代透传（`Open objectives`）、丢弃大块输出写功能内容摘要而非仅路径、保留媒体句柄、以及源语言保持规则（不擅自将中文对话压缩成英文摘要）；③ **Context X-Ray 展示层 i18n 与轻量 Cache Miss 归因**：Desktop / TUI 的 Context X-Ray 7 层标签与说明走 `en`/`zh-CN` i18n（展开原文仍展示真实发往模型的英文 Prompt），并参考 `billion-context` Cache Ledger 口径拆解 4 类 Cache Miss 归因（正常新增后缀 / 压缩重付 / 上游 TTL 过期 / 模型或前缀变更）。 | `cargo nextest run -p kiana-resources -p kiana-compaction -p kiana-session` 全绿；主会话与 Work/Fleet 线缆抓包确认静态前缀哈希跨轮/切语言 100% 稳定且 `<output_language>` 生效；压缩回归验证中文对话摘要保持中文、历史指令不复燃、未完成目标不丢失；`check_i18n_catalog.py` 通过。 |

---

## 五、Batch 3：TUI 同构换壳与历史减负（`U3`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **U3-S1** | `U0-S1`, `R1a-S1` | `crates/kiana-theme/**` | ① 按 [UI/UX 规格 §10.2](../../specs/KIANA_UIUX_IDE_TUI_SPEC.md#102-rust-侧-kiana-theme-零破坏兼容扩展约束) 在既有 56 token 末尾追加 8 个自带同槽 `fallback` 的可选透明驾驶舱 Token（不破坏旧主题 Schema）；② 新增 `islands-dark.json` / `islands-light.json`、OpenCode 精选套系及 WCAG AA ≥ 4.5:1 色盲/高对比度主题；③ 补齐高频语言语法高亮与 `NO_COLOR`/16 色降级。 | `COLORTERM=truecolor cargo nextest run -p kiana-theme` 全绿；既有主题 Schema/fallback 回归 100% 通过；WCAG 对比度测试通过。 |
| **U3-S2** | `U3-S1`, `W22-S2` | `crates/kiana-interactive/src/cockpit/**`、`crates/kiana-interactive/src/interactive_mode/**`、`crates/kiana-interactive/src/workbench/operations/i18n.rs` | ① 新建小模块（单文件 ≤ 600 行）：`pulse_bar.rs`（1 行 Top Pulse，60 列渐进裁剪）、`exec_cell.rs`（Codex 折叠探索）、`decision_card.rs`（思路/决策卡 + `[s]` 纠偏）、`inspector_drawer.rs`（`Ctrl+B` 右侧 Plan/Changes/验收/Context 抽屉）、`bottom_pane.rs`（5 级抢占统一底部槽：首跑向导/审批/提问/纠偏/Composer，兼容非 CSI-u + `Tab` 带意见拒回）、`command_palette.rs`（`Ctrl+K` 模糊面板）；② 主屏流式保原生选字复制，按需切备用屏。 | `COLORTERM=truecolor cargo nextest run -p kiana-interactive` 全绿；`check_i18n_catalog.py` 与 `check_architecture.py` 退出 0；满足 `UI-09` 核心项。 |
| **U3-S3** | `U3-S2` | `crates/kiana-interactive/src/components/**`、`crates/kiana-coding-agent/tests/**` | ① 移除遗留彩蛋（`easter_egg_3d.rs`、`armin.rs`、`earendil_announcement.rs`）；② 确认功能 100% 由 `CommandPalette` + `BottomPane` 承接后，下线旧巨石 selector（`settings_selector`、`tree_selector`、`session_selector`、`config_selector`、`permissions_dialog`、`tasks_dialog`），净减 >700KB 历史债；③ 跑通 7 类终端矩阵、中文 IME 硬件光标、CJK 词级 Diff、`--help` < 15ms 与首屏 < 100ms 实机测试。 | `check_cpo_redlines.py --strict` 退出 0；`UX-01..03`、`CJK-01`、`UI-09/10` 实机留证 PASS。 |

---

## 六、Batch 4：公司级 CI / QA / 诊断与签名发布（`U4` + `REL`）

| 切片 ID | 依赖 | 精确可写路径 | 核心实施内容 | 可判定验收命令与出口 |
|---|---|---|---|---|
| **REL-S1** | `R1a-S1` | `.github/workflows/gate-check.yml`、`deny.toml`（新增） | 按 [发布治理规范 §4.1](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#41-对照现有-githubworkflowsgate-checkyml-的-6-项实盘补洞) 补齐 `gate-check.yml` 全部缺口：① 加入 `check_desktop_isolation.py` + `check_i18n_catalog.py`；② 升级全工作区 37-crate Clippy 与 `COLORTERM=truecolor`；③ 加入 `desktop/ui`、`desktop/src-tauri`、`sdks/{ts,py}` 测试作业；④ 接入 `cargo-audit`、`cargo-deny`（CVE + 许可证白名单）与 `npm audit --audit-level=high`。 | YAML 静态校验 + `actionlint` 零告警；本地模拟运行新增检查项全绿。 |
| **REL-S2** | `R1a-S1` | `crates/kiana-coding-agent/src/doctor/**`、`crates/kiana-desktop-core/src/redact.rs`、`CHANGELOG.md`、`CONTRIBUTING.md`、`.github/CODEOWNERS`、`.github/ISSUE_TEMPLATE/**`、`.github/pull_request_template.md`、`SECURITY.md` | ① 实现 `kiana doctor --bundle <path.zip>` 与 Desktop「导出诊断包」（强制脱敏 Key/Token/`ksh:`/代理账密/隐私路径，导出前可预览）；② 补齐稳定错误码到 [troubleshooting.md](../../guide/troubleshooting.md) 的映射；③ 建立根 `CHANGELOG.md`、`CONTRIBUTING.md`、`CODEOWNERS`、Issue/PR 模板，并在 `SECURITY.md` 补全漏洞披露通道。 | 脱敏诊断包单测（注入假秘钥 0 泄漏）+ `kiana doctor --bundle` 真实命令实测通过；`check_architecture.py --check-docs` 通过。 |
| **REL-S3** (`U4`) | `U2-S2`, `U2-S3`, `U3-S3`, `M0-S2`, `AF-S4`, `R4a` | `desktop/ui/tests/e2e/**`、`desktop/src-tauri/tests/**`、`scripts/usability/**` | ① 验证 `kiana-host` 强杀后的 Desktop 只读保活、草稿保留与 `last_seq` 自动 Resync（`UI-08`）；② 落地 Playwright **5 条真实二进制金链路 E2E** 与关键页面视觉截图回归；③ 跑通 **大仓性能与资源压测**（10 万文件仓、500 轮长会话、内存/CPU/冷启 P95）与 **安全红队用例**（恶意 hooks、Prompt Injection、跨站 Origin/CSP）；④ 执行首批 5 任务 Dogfooding 可用性回归并清零 P0 UX 缺陷；⑤ 联合核验 `MAW-01..12` 真机闭环。 | `UI-01..12`、`MAW-01..12`、`DESK-01`、`G0/G1/G2/WORK-01/VER-01` 全部实机留证 PASS；性能压测达标。 |
| **REL-S4** (`U4`) | `REL-S1`, `REL-S2`, `REL-S3` | `.github/workflows/release.yml`、`scripts/check_release_artifacts.py`、`docs/release/release-process.md` | ① 升级 `release.yml` 同步打包 `kiana`、`kiana-rpc`、`kiana-host`、三平台 Desktop 安装包（`.dmg`/`.msi`/`.AppImage`·`.deb`）、根 `CHANGELOG.md` 与 **SBOM（CycloneDX JSON）**；② 接入 macOS 签名+公证、Windows Authenticode 签名与 Ed25519 自更新验签；③ 核验发布产物 **0 `reference_project/` 混入、0 OpenCode 品牌残留**；④ 同步修订 `release-process.md`（更正过时的非 Linux 沙箱描述）并在真实 Actions 跑通一次 `v1.0.0-alpha.1` 预演 + 真实安装/升级/回滚验证。 | `scripts/check_release_artifacts.py` 退出 0；三平台真机安装 → 运行 → 升级 → 回滚 → 卸载实测留证；满足 [v1.0 Go/No-Go 总检查表](../../release/RELEASE_ROADMAP_AND_GOVERNANCE.md#7-go--no-go-发版放行总检查表)。 |

---

## 七、v1.0 收口后的自然续接（v1.1 与 v2.0 入口）

- **`v1.0` 发布并进入日常自举稳定后**，无需重排架构即可顺滑进入：
  - **`v1.1`**：按原 `W23`/`W24`/`W25` 切片收口 `R3a`（PTC 盘缓存 / Memory / Hooks 2.0 / MCP / Toolbox / 扩展，并新增 **`R3a-Fold`：参考 `billion-context` 在 `kiana-compaction` 原生 Rust 实现的模型驱动分层增量折叠内核** —— 稳定消息引用 `mNNNNN`、Tier 1→2→3 块谱系、增量步长 Nudge 且隐去窗口百分比、保留模型拒绝权、压完隐藏压缩噪声、`decompress-to-file` 结合 `artifact://` 不破坏前缀缓存、首条用户消息 Pin 与 `pairSafeAnchorIndex` 守卫、完整 Cache Ledger & Fold Economics 账本、`Load-bearing` vs `Surface` 提示词覆写风险门禁；不引入外挂 MITM 代理、不替代 `WorkStore`/`Facts` 权威账本与 `rg`/`lsp` 精确检索，须经 `kiana-evals` 同预算配对消融打赢现有压缩器后方可晋升默认，若复用 `billion-context` 代码须严格履行其 MIT 附加产品出处标注条款）、`R3b`（双向 ACP v1/v2，且可由 `fleet.spawn(harness="acp")` 统一纳管外部代理）、`R4b`（SSH/Docker、`kiana-env` 随包发版、Rust/TS/Python 三语言 SDK 发包与真实互通矩阵、OTLP），并补齐 **Desktop 可视化拖拽工作流节点画布（Visual DAG Canvas，双向同步 `.kiana/workflows/*.yaml`）**。
  - **`v2.0`**：收口 `R5a`（云主 PM 双模 / `new-api` 计费 / 四层同步）、`R5b`（EasyTier 无 TUN P2P / 4 大边缘兜底 / 将 `U1` 建好的 OpenCode 响应式壳同步复用到 `../kiana-cloud/web` PWA / IM / Kiana Hub）与 `R6`（Grand Gate IV + 389 复评 ≥ 8.2 + §12.3 科学证伪报告）。
