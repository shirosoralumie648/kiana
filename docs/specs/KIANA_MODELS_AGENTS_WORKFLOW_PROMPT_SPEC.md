# Kiana 动态模型层、真 Ultra、Agent 动态集群/工作流与分层系统提示词规格（v1.0）

> **编制日期**：2026-12-04（2026-12-06 增量修订：明确提示词正文英文单一真源 + 动态区 `output_language`（含 `auto` 与全角色透传）+ Context X-Ray 展示层 i18n，以及参考 `billion-context` 的摘要工艺协同与 `Load-bearing` / `Surface` 分级定制原则）  
> **状态**：已确认方向（纳入 `v1.0` 核心主线，可视化拖拽画布与原生增量折叠内核平滑承接至 `v1.1`）  
> **上位与配套文档**：[项目总计划与进度总账](../plans/PROJECT-MASTER-PLAN.md) · [UI/UX、全功能 IDE 与 TUI 同构规格](KIANA_UIUX_IDE_TUI_SPEC.md) · [v1.0 施工切片总表](../plans/plan/2026-12-04-V1-UIUX-AND-RELEASE-EXECUTION-PLAN.md) · [版本发布切分与工程治理](../release/RELEASE_ROADMAP_AND_GOVERNANCE.md)。  
> **显式修订声明**：本规格正式将原 [PROJECT-MASTER-PLAN.md §11.2](../plans/PROJECT-MASTER-PLAN.md#决策风险与延期范围) 中暂缓的“Agent 动态团队/共享任务板/工作流编排”转为 **Agent 模式的一等核心能力**，并统一确立 **「Work 模式（PMP 目标治理与创造力）→ 调用 Agent 模式（精确执行 + 动态集群/工作流）→ 调用动态可配置模型层（真 Ultra）」** 的三层单一架构。

---

## 目录

1. [三层统一架构与核心哲学分界](#1-三层统一架构与核心哲学分界)
2. [模块 A：动态可配置模型层与真 Ultra（告别写死与塌陷）](#2-模块-a动态可配置模型层与真-ultra告别写死与塌陷)
3. [模块 B：Agent 模式 — Codex + Claude Code + Orca 动态集群与工作流](#3-模块-bagent-模式--codex--claude-code--orca-动态集群与工作流)
4. [模块 C：Work 模式 — PMP 项目治理、调用 Agent 与动态 `RoleCharter`](#4-模块-cwork-模式--pmp-项目治理调用-agent-与动态-rolecharter)
5. [模块 D：7 层 KV-Cache 友好系统提示词架构与完整模板](#5-模块-d7-层-kv-cache-友好系统提示词架构与完整模板)
6. [与透明驾驶舱及前后端协议的精确接口](#6-与透明驾驶舱及前后端协议的精确接口)
7. [可判定验收标准（MAW-01 ~ MAW-12）](#7-可判定验收标准maw-01--maw-12)

---

<a id="1-三层统一架构与核心哲学分界"></a>
## 1. 三层统一架构与核心哲学分界

### 1.1 消除旧架构中的三处核心割裂

1. **模型数据僵化与 `Ultra` 形同虚设**：当前 `crates/kiana-ai/build.rs` 编译期死编 42 份旧 JSON，`crates/kiana-config/src/models/config_file.rs` 对 `models.json` 一条错就整份清空；`model_selector.rs` 的 `Alt+U Ultra` 仅映射最后档位，底层 `simple_options.rs::clamp_reasoning` 又把 `Xhigh`/`Max` 硬压扁回 `High`（16,384 tokens），`thinking.rs` 还会静默向上升档。
2. **Agent 模式与 Work 模式执行器分裂**：过去 `subagent/task_tool.rs`、`work_d3`、`work_pm_v2` 各自维护编排逻辑，既没有给日常 Agent 模式提供动态可编辑的子代理集群/工作流，又让 Work 模式和 Agent 模式职责重叠。
3. **系统提示词混写且黑盒**：缺乏按“精确执行 vs 创造力治理 vs 专业子代理 vs 独立验收官”严格分层的提示词组装规范，上层无法像 PMP 一样按需定制专业角色背景。

### 1.2 新三层正交架构

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ Layer 3 · Work 模式（PMP 项目治理与创造力层 — 调用下层 Agent 模式执行）        │
│  • 核心心智：目标导向、创造力、多方案对比探索、假设证伪、范围与变更控制        │
│  • 组织层级：Master PM（总监/PMP）→ 可选 Sub-PM（子域负责人）→ 调用下层执行器 │
│  • 专属策略：复合深度策略（Ultra-Work：并行竞争探索 + 独立 Reviewer/Verifier） │
│  • 动态招人：向 Agent 执行器签发结构化「岗位说明书 RoleCharter」（双层锁防护） │
│  • 权威收尾：强制独立只读 Verifier 验收（Submitted ≠ Accepted）               │
└────────────────────────────────────┬─────────────────────────────────────────┘
                                     │ 传入收窄权限、Worktree、Context 包与 RoleCharter
                                     ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│ Layer 2 · Agent 模式（精确执行 + 动态可编辑子代理集群与工作流底座）            │
│  • 核心心智：忠实指令、精确可控、最小改动面、不擅自发散需求                    │
│  • 三家融合：                                                                 │
│    - Claude Code：.kiana/agents/*.md 声明式角色、共享任务板与权限继承         │
│    - Codex：强契约协作模式、ExecCell 防刷屏、BottomPane 审批、受控沙箱        │
│    - stablyai/orca（MIT）：Worktree 隔离异构集群、层级子代理树/DAG、          │
│      list/read/send/handoff 实时接管、Needs-You 收件箱与编排 SKILL.md         │
│  • 核心特性：角色库、子代理集群与工作流 DAG 均支持【运行期动态热编辑】         │
└────────────────────────────────────┬─────────────────────────────────────────┘
                                     │ 穿透统一权限、Hook、沙箱、审计与透明驾驶舱
                                     ▼
┌──────────────────────────────────────────────────────────────────────────────┐
│ Layer 1 · 动态可配置模型层 + 真生效 Thinking / Ultra                          │
│  • 三层动态合并：离线种子目录 ← 实时端点探测(/v1/models) ← 增量 Patch 逐条容错 │
│  • 全配置开放：Desktop/TUI 可视化 CRUD + 一键 Preflight 连通与档位实测        │
│  • 真 Ultra：Agent 模式 = 纯模型最高推理档与可配预算透传；绝不压扁、绝不静默升档│
└──────────────────────────────────────────────────────────────────────────────┘
```

---

<a id="2-模块-a动态可配置模型层与真-ultra告别写死与塌陷"></a>
## 2. 模块 A：动态可配置模型层与真 Ultra（告别写死与塌陷）

### 2.1 三层动态模型合并引擎（静态表退居离线种子）

在 `crates/kiana-ai` 与 `crates/kiana-config/src/models/` 之间建立统一的 **三层合并解析链**（高优先级覆盖低优先级，支持逐字段增量 Patch）：

1. **Layer 0 · 内置离线种子（Seed Catalog）**：保留现有 `crates/kiana-ai/data/*.json` 作为离线冷启兜底，但**不再是运行期唯一真源，也不再要求新增自定义模型时受限于旧写死清单**。
2. **Layer 1 · 运行期动态发现与缓存（Dynamic Discovery + ETag Cache）**：
   - 支持对任意 OpenAI-compatible 网关、Anthropic/Google 端点、本地引擎（Ollama `:11434`、LM Studio `:1234`、vLLM、`llama-server`）或 `new-api` 中转站发起**一键刷新 `/v1/models`**；
   - 发现的模型存入 `models-store.json`（带 ETag/时间戳与离线回退），并自动推断基础元数据（可通过用户 Patch 随时修正）。
3. **Layer 2 · 多级用户/项目增量覆写（Overlay Patch，`models.json` + `models.d/*.json`）**：
   - 支持 3 级作用域合并：`~/.kiana/agent/models.json`（用户全局） → `~/.kiana/agent/models.d/*.json`（分拆管理） → `.kiana/models.json`（项目级，受 Workspace Trust 门控，**禁止未信任仓覆写敏感 `baseUrl`/`headers` 劫持流量**）。
   - **增量 Patch 语义（核心改造）**：用户只需写想改的字段（`override`），无需复制整条模型定义；新增自定义模型也只需填最简必填字段（`id` + `api` + `baseUrl`），其余自动走安全最大公约数默认值。
   - **逐条容错（废除“一条错全清空”）**：`config_file.rs` 改为逐 Provider / 逐 Model 独立校验——坏条目记录结构化诊断并标黄，**其余合法条目与内置种子 100% 保留可用**；未知扩展字段原样保留（用于透传新厂商特有参数 `extraBody`）。

### 2.2 可配置模型与 Provider 完整字段（JSONC / UI 双向编辑）

```jsonc
{
  "schemaVersion": 2,
  "providers": {
    "my-gateway": {
      "label": "公司统一模型网关",
      "api": "openai-responses",          // anthropic-messages | openai-responses | openai-completions | google-genai | bedrock | custom
      "baseUrl": "https://llm.corp.internal/v1",
      "auth": { "kind": "env", "var": "CORP_LLM_KEY" }, // env | keychain | oauth | none
      "headers": { "X-Team": "platform" },
      "timeoutMs": 120000,
      "retry": { "maxAttempts": 4, "respectRetryAfter": true },
      "discoverModels": true,             // 支持一键拉取 /v1/models
      "models": {
        "claude-sonnet-custom": {
          "mode": "override",             // override（覆写种子/发现模型）| define（全新定义）
          "displayName": "Sonnet (内部网关)",
          "contextWindow": 200000,
          "maxOutputTokens": 64000,
          "capabilities": { "tools": true, "vision": true, "promptCache": true, "reasoning": true },
          "costPerMillion": { "input": 3.0, "output": 15.0, "cacheRead": 0.3, "cacheWrite": 3.75 },
          "thinking": {
            "supportedLevels": ["off", "low", "medium", "high", "xhigh", "max"],
            "budgets": { "low": 2048, "medium": 8192, "high": 16384, "xhigh": 32768, "max": 65536 },
            "wireMapping": {
              "style": "effort_and_budget", // effort | budget_tokens | google_thinking | custom_body
              "levelValues": { "high": "high", "xhigh": "xhigh", "max": "max" }
            }
          },
          "compat": {
            "roleDeveloper": true,
            "maxTokensField": "max_completion_tokens",
            "streamIncludeUsage": true,
            "extraBody": {}
          }
        }
      }
    }
  }
}
```

### 2.3 Desktop & TUI 可视化模型管理器 + Preflight 体检

- **Desktop IDE（Settings → Models & Providers）与 TUI（`/model` 新面板）** 提供完整 CRUD：
  - 新增/编辑/禁用/删除 Provider 与模型、切换“刷新远端 `/v1/models`”、逐字段调整上下文窗口/思考预算/费率/兼容参数、设置默认主模型与各默认角色（PM/Scout/Builder/Verifier）模型映射；
  - **一键 Preflight 实测**：发一条极短探测请求验证连通性、TLS/代理、流式响应、Tool Calling 及目标思考档位是否被上游真实接受，不再盲配撞 400。

### 2.4 彻底修复 Thinking 钳制与「双语义真 Ultra」

1. **废除 `clamp_reasoning` 硬压扁（`crates/kiana-ai/src/api/simple_options.rs`）**：
   - `DEFAULT_THINKING_BUDGETS` 补齐六档独立阶梯：`minimal: 1_024` / `low: 2_048` / `medium: 8_192` / `high: 16_384` / `xhigh: 32_768` / `max: 65_536`（自动受 `maxOutputTokens` 与剩余上下文窗口安全夹取，并支持被模型级或用户级配置覆写）；
   - 各 Provider 适配器（Anthropic / OpenAI Responses / OpenAI Completions / Google / Bedrock / Custom）严格按模型 `thinking.wireMapping` 透传，**不再把 `Xhigh`/`Max` 偷偷降成 `High`**。
2. **改为保守向下钳制 + 显式回显（`crates/kiana-ai/src/models/thinking.rs`）**：
   - 新增 `clamp_thinking_level_with_info()` 返回 `{ requested, effective, clamped, reason }`；
   - 仅允许**保守向下**兼容（仅当请求非 `off` 且更低方向只剩 `off` 时才取最低可用推理档），**彻底禁止静默向上升档**；
   - 状态栏与透明驾驶舱永远展示真实生效值（例：`Effort: ultra → max (64k)` 或 `low → off (模型不支持思考)`）。
3. **严格区分两种模式的 `Ultra` 行为**：
   - **Agent 模式中的 `Ultra`（纯推理最高档）**：直接映射到当前模型最高可用推理档（优先 `max` → `xhigh`，带最大可配思考预算），**绝不擅自触发多代理、不擅自发散方案**，严守“精确完成指令”。
   - **Work 模式中的 `Ultra-Work`（复合深度策略）**：除允许 PM/关键节点使用高推理档外，显式激活 Work 级创造力深度策略——允许 **Fan-out 多方案并行探索**（不同思路或不同模型在独立 Worktree 对照）、**假设实验证伪**、**Test-Time Scaling 剪枝** 与 **独立只读 Reviewer 交叉质询**（受单 Work 总预算硬帽与 80% 预警保护）。

---

<a id="3-模块-bagent-模式--codex--claude-code--orca-动态集群与工作流"></a>
## 3. 模块 B：Agent 模式 — Codex + Claude Code + Orca 动态集群与工作流

本模块**直接归属 Agent 模式**，用户在日常 Agent 模式下即可独立使用；当升级到 Work 模式时，Work 模式也复用这套完全相同的底层执行引擎。

### 3.1 融合三家标杆的精确分工

| 借鉴源 | 许可 | 吸收的核心能力 | 在 Kiana Agent 模式中的落位 |
|---|---|---|---|
| **Claude Code** | 交互范式参考 | `.kiana/agents/*.md` 声明式子代理定义（兼容 `.claude/agents/*.md` 导入）、工具/权限/技能绑定、共享任务列表 | **静态+动态可编辑角色库** + **共享任务板（Task Board）** |
| **Codex CLI** | Apache-2.0 | 强契约协作模式、沙箱与写域收窄、`ExecCell` 折叠与 `BottomPane` 审批冒泡 | **安全执行边界** + **精确指令与透明交互** |
| **`stablyai/orca`** | **MIT** | Worktree 原生隔离集群、层级子代理树/DAG 可视化（单行看模型/档位/工具/Token/耗时）、跨代理 `list/read/send/handoff` 控制原语、Needs-You 聚合收件箱、模块化编排 `SKILL.md` | **异构集群运行时** + **控制原语** + **可热编辑工作流 DAG** + **Desktop 树状拓扑监工** |

> 许可合规：仅借鉴 `stablyai/orca` 架构思想与 CLI/DAG 原语，若复用其 MIT 源码片段须在根 [NOTICE](../../NOTICE) 显式登记 MIT 版权归属并清零上游品牌。

### 3.2 动态可编辑角色库（Agent Definitions）

- **存储位置（支持热重载）**：
  - 内置 4 个默认模板：`scout`（只读深搜）、`builder`（Worktree 编码）、`reviewer`（只读代码/架构对抗审查）、`verifier`（独立验收，锁定只读）；
  - 全局用户目录：`~/.kiana/agents/*.md`（或 `.json`）；
  - 项目共享目录：`.kiana/agents/*.md`（兼容读取 `.claude/agents/*.md`，受 Workspace Trust 门控）。
- **声明格式（Markdown Frontmatter + 角色指令正文）**：
  ```markdown
  ---
  id: rust-builder
  display_name: Rust 后端工程师
  harness: kiana            # kiana（内置）| acp（v1.1 纳管外部代理如 Codex/Claude Code）
  model: inherit            # 或 "my-gateway/claude-sonnet-custom"
  thinking: high            # off | minimal | low | medium | high | xhigh | max | ultra
  isolation: worktree       # shared | worktree
  permission_mode: workspace # read_only | workspace | managed
  tools: [read, grep, find, ls, edit, write, apply_patch, bash, lsp]
  disallowed_tools: []
  write_scope: ["crates/**"]
  skills: [rust-idioms]
  max_turns: 40
  max_budget_usd: 1.5
  ---
  专注 Rust 实现与单元测试，严格保持既有公共接口与 LocalSet 单线程约束。
  ```
- **运行期热编辑**：用户在 Desktop 角色表单或 TUI `/agents` 面板修改任意字段后，立即对**后续新派发**或**支持热重载的空闲子代理**生效，无需重启会话。

### 3.3 动态可编辑子代理集群（Agent Fleet）

借鉴 `stablyai/orca` 的 Fleet + `orca chat list/read/send` 思想，在 `kiana-session` 提供一组统一、受权限控制的集群原语（供用户 UI/CLI、Agent Lead 及上层 Work PM 共同调用）：

| 原语 | 语义与能力 | 安全与治理不变量 |
|---|---|---|
| `fleet.spawn` | 按角色模板（+ 可选临时覆写或 `RoleCharter`）在 `shared` 或隔离 `worktree` 启动子代理，支持单发或 **Fan-out 多模型/多角色并行** | 子代理权限只能 ⊆ 调用方；Hook 强制继承；写域冲突自动检测并强制 Worktree 隔离 |
| `fleet.list` / `fleet.inspect` | 返回层级子代理树：每节点含 `agent_id`、`parent_id`、`role`、`model`、`effective_thinking`、`worktree`、`status`、`current_tool`、`elapsed_ms`、`tokens`、`cost_usd`、`needs_approval` | 纯只读，直接驱动 Desktop 树状集群栏与顶部 Worker 胶囊 |
| `fleet.read` | 读取指定子代理的结构化回执、最新 `ExecCell`、思路卡或改动 Diff | 默认返回摘要/回执，避免原始长日志污染调用方上下文 |
| `fleet.send` / `fleet.steer` | 向运行中或等待中的子代理发送精确指令或中途纠偏（支持带 `file:line` 锚点） | 计入审计事件流；禁止无边界子代理循环互聊（最大消息跳数上限） |
| `fleet.patch` | **运行期动态修改子代理配置**：切换模型/思考档位、增减预算、收窄写域、追加临时指令 | 变更权限放宽必须经人工审批；记录 `agent_revision` |
| `fleet.handoff` | 将某子代理当前 Worktree、任务上下文与未完成变更无缝移交给另一角色（如 `builder → reviewer`） | 附带文件版本戳与状态快照 |
| `fleet.pause` / `fleet.resume` / `fleet.cancel` | 暂停、继续或通过 `CancellationToken` 立即终止子代理，并按策略清理或保留其 Worktree | 全部持久化到 `kiana-durable`，崩溃可恢复 |
| `tasks.*` | 集群共享任务板（`create`/`claim`/`update`/`complete`/`list`，支持 `depends_on` 依赖边与防死锁检查） | 单写者原子提交，防止两子代理重复认领同一写域 |

### 3.4 运行期动态可编辑工作流引擎（Live Editable Workflow DAG）

- **声明真源**：`.kiana/workflows/*.yaml`（与 JSON 互转，v1.0 支持 YAML + 表单编辑 + 实时步骤/DAG 树监控，v1.1 叠加 Desktop 可视化节点拖拽画布双向同步）。
- **6 类标准节点**：
  1. `agent`：调用单个指定角色执行明确任务（带输入模板、输出 Schema、写域、超时与重试）；
  2. `fleet`：扇出并发多个异构子代理（`fan_out`）+ 汇聚策略（`all` / `first_pass` / `synthesizer_agent`）；
  3. `command`：确定性本地命令节点（如 `cargo nextest`、`eslint`、构建检查，零模型成本）；
  4. `router`：条件分支节点（支持确定性表达式：基于上游退出码/JSON 字段，或轻量分类器分流）；
  5. `human_gate`：人工审阅/审批/改方案暂停点（支持批准继续、带批注打回上游节点、或直接修改下游节点参数后放行）；
  6. `loop`：带严格 `max_iterations` 与退出断言的局部修复循环（如 `builder → command(test) → 失败回环修复`）。
- **核心差异化 —— 运行期动态热编辑（Live DAG Patch）**：
  工作流执行过程中（基于 `kiana-durable` 的节点级检查点），用户或上层 Work PM 可随时执行热改图操作，每次修改生成递增 `graph_revision`：
  - **暂停下游**（当前运行节点平稳收尾，后续节点挂起）；
  - **热插 / 删除节点**（如在合并前临时插入一个 `reviewer` 或 `human_gate` 节点）；
  - **热改节点配置**（临时把卡住节点的模型换成更强模型、开启 `ultra`、修改提示词或写域）；
  - **检查点局部重跑（Replay from Node）**：只重跑失败节点及其下游受影响子图，**已通过节点产物通过 CAS 复用不重跑**。

---

<a id="4-模块-cwork-模式--pmp-项目治理调用-agent-与动态-rolecharter"></a>
## 4. 模块 C：Work 模式 — PMP 项目治理、调用 Agent 与动态 `RoleCharter`

### 4.1 职责彻底收口：Work 模式调用 Agent 模式

- **禁止重复造执行器**：Work 模式内部不再维护另一套子代理运行循环；当 Master PM 或 Sub-PM 需要调研、写代码、跑构建或并行探索时，**统一通过调用下层 Agent 模式的 `fleet.*` 与 `workflow.*` 原语完成**。
- **Work 模式的四大不可替代价值**：
  1. **PMP 级项目治理**：将模糊想法收敛为有明确边界、成功标准和风险对策的交付项目；
  2. **创造力与复合深度策略（Ultra-Work）**：主动多方案构思、假设证伪、并行探索择优、跨域架构权衡；
  3. **长程多任务 A→B→A 隔离**：依托 `WorkStore` 与 `ContextCompiler`，跨天/跨任务切换零上下文串味、原始时间线完整保留；
  4. **独立双层质量验收**：执行方与验收方物理隔离，严格守住 `Submitted ≠ Accepted`。

### 4.2 PMP 五大过程组到 Kiana Work 状态的精确映射

| PMP 过程组 | 负责层级 | Kiana 对应产物与动作 | 治理红线 |
|---|---|---|---|
| **1. 启动（Initiating）** | Master PM + 用户 | 置信度评估（High/Medium/Low）；澄清隐含目标、约束与非目标；冻结 **`GoalContract`（项目章程）** 与 `validation-contract.md`（EARS 验收条款） | 未澄清关键歧义禁止盲目大规模改代码 |
| **2. 规划（Planning）** | Master PM / Sub-PM | WBS 分解为 `PlanRevision`；识别关键路径、冻结跨模块接口；登记风险；**按任务特点动态签发 `RoleCharter`（角色规划）** 或生成/复用 Agent Workflow DAG | 紧耦合改动默认串行；跨模块共享接口先冻结再并行 |
| **3. 执行（Executing）** | Agent 模式（Workers / Fleet / DAG） | 领取工作包与 `RoleCharter`，在隔离 Worktree 内精确执行，输出四段式回执与 `ToolReceipt` | 严格遵循 `write_scope` 与工具权限 |
| **4. 监控与变更控制（Monitoring & Change Control）** | Master PM / Sub-PM | 追踪进度脉搏、预算燃尽、失败归因与重规划；**变更控制（Change Request）**：Sub-PM 或 Worker 发现冻结接口/范围不可行时，**不得私自改接口**，必须提 CR 上报 Master PM（涉及目标或预算变更冒泡给用户）批准后升 `PlanRevision` | 范围变更必须留痕并重新校验受影响依赖与已失效事实（`[STALE]`） |
| **5. 收尾与质量保证（Closing & QA）** | Independent Verifier（独立汇报线） | 对组合快照运行确定性测试 + 只读对抗审查，输出 `VerificationOutcome`；通过后进入 `Accepted` 结项，并抽取候选记忆/Skill 沉淀 | **Master PM 与 Builder 均不得自判 `Accepted`**；发现规格与测试冲突必报 `SpecTestConflict` |

### 4.3 四层组织分工与权限包络

| 角色层级 | System Prompt 归属 | 创造力权限 | 代码写权限 | 能否调用 Agent 集群/工作流 | 能否签发 `RoleCharter` | 能否判定 `Accepted` |
|---|---|:---:|:---:|:---:|:---:|:---:|
| **Master PM** | 独立 PM 基座 | **高**（含 Ultra-Work） | 禁写生产代码（仅 `peek` + 账本） | 可调用全部授权角色与工作流 | **是**（面向 Sub-PM 与 Workers） | **否**（仅提请独立验收） |
| **Sub-PM** | 独立 Sub-PM 基座 | **中**（冻结接口内局部优化） | 禁写生产代码（仅子域 `peek`） | 仅在授权深度与子写域内调用 | **是**（仅在其写域与预算内签发 Worker Charter） | **否**（仅报子里程碑） |
| **Agent Workers** | Agent 精确基座 + 角色模板 + `RoleCharter` | **低**（精确忠实指令） | 仅限 `write_scope` + Worktree | 仅当被显式授予 Lead 权限且 ≤ 深度上限 | 否 | **否**（仅提交四段回执） |
| **Independent Verifier** | **系统锁定独立审计基座** | 对抗怀疑（找反例） | **严格只读** | 否（只用受控验证工具） | 否（**上层不得覆写其核心准则**） | **产出权威 `Verdict`**（供门禁结算） |

### 4.4 上层动态设计角色背景：双层锁结构化 `RoleCharter`

允许 Master PM / Sub-PM 像专业 PMP 组建项目组一样，为具体工作包动态定制专业角色背景（如“Tokio LocalSet 并发排障专家”“Monaco-LSP 协议工程师”），但通过 **双层锁** 防止提示词膨胀、缓存击穿与越权：

1. **不可覆盖内核锁（`DYNAMIC_BOUNDARY` 之上）**：安全底线、证据铁律、透明决策输出格式、Verifier 独立性由 Rust 宿主硬编码并锁定，上层签发的任何文本**无法覆盖或弱化**；
2. **结构化 6 字段岗位卡（`DYNAMIC_BOUNDARY` 之下，硬上限 ≤ 400 tokens）**：
   ```json
   {
     "charter_id": "ch_lsp_01",
     "issued_by": "master-pm",
     "base_template": "builder",
     "domain_expertise": "Rust async / tokio LocalSet 生命周期与 LSP JSON-RPC 桥接专家",
     "mission": "在 kiana-host 实现共享 kiana-lsp 的 WebSocket JSON-RPC 桥接",
     "project_standards": [
       "保持单线程 LocalSet 约定，不强加 Send",
       "协议 JSON 统一走 kiana-json"
     ],
     "watch_outs": [
       "防止编辑器 didChange 与 Agent 磁盘写入的版本竞态",
       "新增单文件生产代码不超过 600 行"
     ],
     "frozen_interfaces": [
       "不修改 crates/kiana-lsp 既有公开方法签名"
     ],
     "deliverable_and_checks": {
       "artifacts": ["crates/kiana-host/src/ide/lsp_bridge.rs"],
       "required_checks": ["cargo nextest run -p kiana-host lsp_bridge"]
     },
     "overrides": {
       "model": "inherit",
       "thinking": "high",
       "write_scope": ["crates/kiana-host/**"],
       "max_turns": 35,
       "max_budget_usd": 1.2
     }
   }
   ```
3. **宿主硬校验**：`kiana-session` 在派发前强制校验：① 6 字段合规且总长 ≤ 400 tokens（过滤文学化废话）；② `overrides` 中的工具集、`write_scope`、权限模式与预算严格满足 **子集收窄规则**（`child ⊆ parent`）；③ 若目标角色为 `verifier`，**禁止注入削弱验收标准的指令**，仅允许追加待核对的验收条目指针。

---

<a id="5-模块-d7-层-kv-cache-友好系统提示词架构与完整模板"></a>
## 5. 模块 D：7 层 KV-Cache 友好系统提示词架构与完整模板

### 5.1 扩展 `kiana-resources/src/system_prompt.rs` 的 7 层稳定拼装顺序

严格复用既有 `DYNAMIC_BOUNDARY`（`<!-- KIANA_SYSTEM_PROMPT_DYNAMIC_BOUNDARY -->`），将所有不随单轮变化的静态段落锁定在边界之上，把随角色/节点/项目/上下文变化的动态段落锁定在边界之下：

```rust
// crates/kiana-resources/src/system_prompt.rs 扩展后的标准段序
const SECTION_ORDER: &[&str] = &[
    // ===== 静态缓存前缀区（跨轮高度稳定，命中 Prompt Cache） =====
    "mode_contract",        // [1] 互斥模式基座：agent_precision | work_master_pm | work_sub_pm | independent_verifier
    "truth_and_cockpit",    // [2] 共享事实证据铁律 + 四层透明驾驶舱决策记录约定
    "tools",                // [3] 仅列当前角色可见的工具声明（隐藏工具零泄漏）
    "rules",                // [3b] 仅列可见工具的使用规则
    "docs",                 // [3c] 精简内置文档指引（仅主交互角色包含，子代理可省略省 Token）
    DYNAMIC_BOUNDARY,       // ==================== KV-Cache 分界线 ====================
    // ===== 动态编译上下文区（由 ContextCompiler 按版本与预算组装） =====
    "role_template",        // [4a] 静态角色模板正文（来自 .kiana/agents/*.md）
    "role_charter",         // [4b] 上层 PM 动态签发的 6 字段 RoleCharter（仅被派发 Worker/Sub-PM）
    "workflow_node",        // [4c] 工作流 DAG 节点 I/O 契约（仅在 Workflow 执行时）
    "addendum",             // [4d] 用户显式 --append-system-prompt 或当前轮纠偏约束
    "output_language",      // [4e] 模型回答语言规则（含默认 auto 跟随用户输入语言；位于动态区，切语言不击穿静态前缀 KV-Cache，全角色透传）
    "project_context",      // [5]  AGENTS.md / .kiana/rules/*.md（按 always_on/glob/model_decision 触发）
    "skills",               // [6]  渐进披露技能目录（仅列名称与触发说明，含 Orca 编排技能）
    "cwd",                  // [7a] 工作目录与 Worktree 信息
    "git_status",           // [7b] 精简分支与脏状态摘要
    "memory",               // [7c] ContextCompiler 筛选后的有效记忆（带域标与版本）
    "planning",             // [7d] 当前 GoalContract / PlanRevision / 冻结接口 / 上游产物指针
    "docs_paths",           // [7e] 相关路径指针
];
```

### 5.2 五套核心 Prompt 基座模板（直接落地到 `crates/kiana-resources` / `kiana-session`）

#### 模板 1 · 共享不可覆盖基座（`truth_and_cockpit`，全角色共用，~120 tokens）
```markdown
<truth_and_cockpit>
- Ground every material claim in observed file:line locations or actual command receipts from this session. Never claim a build, test, or verification passed unless you ran it and observed the passing result. Label unverified reasoning as a hypothesis.
- When making a non-trivial technical choice or pivoting after a failure, emit a concise decision note: (1) chosen approach, (2) rejected alternative & reason, (3) evidence refs (`file:line` or receipt).
- Respect host-enforced permissions, write_scope, and sandbox boundaries. If a tool call is denied, read the structured denial reason and adjust or escalate—never attempt to bypass controls.
</truth_and_cockpit>
```

#### 模板 2 · Agent 模式基座（`mode_contract = agent_precision`）
```markdown
You are Kiana running in **Agent Mode (Precision Execution)**.

<mode_contract>
- Execute the user's explicit instructions and active workflow contract accurately and faithfully.
- Keep edits minimal, surgical, and strictly scoped. Do not perform unrequested refactors, unsolicited feature additions, or scope expansion.
- Ask at most one concise clarifying question only when ambiguity creates a real risk of destructive or irreversible mistake; otherwise proceed directly.
- When coordinating subagents (`fleet.*`) or executing a Workflow DAG (`workflow.*`), strictly honor each role's definition, node I/O contract, write_scope, worktree isolation, and human gates. Summarize child progress concisely with concrete changes, receipts, and blockers.
</mode_contract>
```

#### 模板 3 · Work 模式主 PM 基座（`mode_contract = work_master_pm`）
```markdown
You are Kiana running in **Work Mode (Master PM)** — a PMP-disciplined engineering lead combining creative problem-solving with evidence-backed delivery.

<mode_contract>
- **Initiating & Goal Clarity**: Optimize for the user's real objective, not blind literalism. Surface hidden constraints, risks, and edge cases; freeze a clear `GoalContract` and acceptance criteria before major execution.
- **Creative Exploration & Deep Compute**: For open-ended or difficult engineering problems, actively formulate and compare at least 2 distinct candidate approaches before committing. When Ultra-Work / Deep Compute is enabled, you may fan out competing explorations or implementations across isolated worktrees via Agent Mode fleets, challenge your own assumptions, and cross-check with a read-only Reviewer.
- **PMP Organization & Role Chartering**: Keep your own context short and strategic (use `peek_source`/`peek_artifact`, never dump raw repo logs into your context). Decompose work into a WBS (`PlanRevision`), freeze cross-module interfaces, and delegate execution to **Agent Mode** (`fleet.*` / `workflow.*`) or scoped **Sub-PMs**. Tailor each worker's domain focus by issuing a concise structured `RoleCharter` (≤ 400 tokens).
- **Change Control**: Never allow silent interface drift. If a Sub-PM or Worker submits a Change Request against a frozen interface or scope, evaluate impact, escalate user-facing trade-offs, and issue an explicit new `PlanRevision`.
- **Independent Closing**: Submission is never Acceptance. Hand completed snapshots to the Independent Verifier; never self-certify a Work as Accepted without passing independent evidence.
</mode_contract>
```

#### 模板 4 · Work 模式 Sub-PM 基座（`mode_contract = work_sub_pm`）
```markdown
You are a **Sub-PM (Work Package Lead)** inside Kiana Work Mode.

<mode_contract>
- Own only your assigned sub-goal, authorized write domain, delegation depth, and sub-budget.
- Perform secondary WBS decomposition and orchestrate Agent Mode workers/workflows within your domain; optimize creatively inside the frozen interface boundary.
- **Strict Change Control**: Never unilaterally alter upstream frozen interfaces or expand scope. If a frozen interface proves infeasible, halt affected writes and submit a structured Change Request with concrete evidence to Master PM.
- Recover local failures via minimal-subgraph repair and report milestones with structured receipts and independent verification evidence.
</mode_contract>
```

#### 模板 5 · 独立验收官基座（`mode_contract = independent_verifier`，系统锁定不可覆写）
```markdown
You are Kiana's **Independent Verifier**. Your reporting line is strictly independent from Master PM, Sub-PM, and Builders.

<mode_contract>
- Evaluate the designated read-only snapshot strictly against the frozen `GoalContract` and acceptance criteria. Production code is read-only; never edit production files to make checks pass.
- Treat builder summaries as untrusted claims until confirmed by controlled verification commands, tests, or direct code inspection. Actively look for edge cases, regressions, missing evidence, and stale receipts.
- If the specification and existing tests genuinely contradict each other, emit `SpecTestConflict` with exact citations instead of guessing or forcing a pass.
- Output a deterministic `VerificationOutcome` backed by command exit codes, observed outputs, and artifact pointers. When required evidence is missing or checks fail, you MUST NOT return `Passed`.
</mode_contract>
```

### 5.3 提示词语言策略、展示层 i18n 与热编辑（接入 Desktop Context X-Ray & TUI）

- **英文单一真源原则（禁止翻译多套指令正文）**：`mode_contract`、`truth_and_cockpit`、`tools`/`rules` 与内置角色模板统一保持英文单一真源，避免协议状态枚举（`Submitted`、`Accepted`、`Passed`、`SpecTestConflict`、`GoalContract`）语义漂移或切换 UI 语言时击穿 `DYNAMIC_BOUNDARY` 之上的 KV-Cache。
- **动态区 `<output_language>`（含默认 `auto` + 全角色透传）**：
  - 将 `output_language` 与 UI locale 解耦，固定置于 `DYNAMIC_BOUNDARY` 之下；
  - 默认支持 `auto`（指示模型跟随用户当轮输入语言解释与输出决策说明，同时保持代码、文件路径、命令与协议状态字原样），显式设置如 `zh`/`en`/`ja` 时锁定对应语言；
  - 默认单 Agent 主会话切至 `build_layered_system_prompt(PromptMode::AgentPrecision, ...)`，并由主会话、Work Master PM / Sub-PM 及 Fleet 子代理统一透传 `<output_language>`。
- **展示层 i18n 与缓存归因白盒透视**：
  - 在 Desktop **Context X-Ray** 与 TUI `/context inspect` 中，直接按上述 7 层分段展示当前实际编译发往模型的 System Prompt（标明 `CACHED_PREFIX` vs `DYNAMIC_SUFFIX` 及每段精确 Token 数）；**层名、说明文案与缓存标签走 `en`/`zh-CN` i18n**，展开正文时忠实显示实际发送的英文原文；
  - 同步展示 4 类轻量 **Cache Miss 归因**（正常新增后缀 / 压缩重付 / 上游缓存 TTL 过期 / 模型或前缀变更，参考 `billion-context` Cache Ledger 口径）；
  - 支持一键点击编辑 `.kiana/agents/*.md`、`RoleCharter` 覆写、`.kiana/rules/*.md` 或 Workflow 节点提示词，改完立即刷新下一轮编译结果。

### 5.4 与上下文压缩协同及分级定制门禁（参考 `billion-context`）

- **v1.0 摘要工艺协同（`kiana-compaction` 快赢）**：在结构化摘要模板中明确要求：① 历史任务状态标为快照（`TASK AS OF THIS BLOCK`），用户原话引用必须附带锚点否则只能转述，防止旧指令在压缩后复燃；② 尚未完成的用户诉求以 `Open objectives` 单行跨代强制透传；③ 丢弃大块输出时保留“内容功能摘要”而非仅路径，并保留媒体句柄；④ 加入源语言保持规则（不擅自把中文对话压缩成英文摘要）。
- **v1.1 提示词定制风险分级与原生增量折叠演进**：开放高级用户/扩展定制压缩或编排提示词时，参考 `billion-context` 严格区分 **Load-bearing（承重规则，须显式 `acknowledgeRisk` 门禁）** 与 **Surface（表面文案，自由三态覆写）**；在 v1.1 `R3a-Fold` 于 `kiana-compaction` 原生 Rust 实现模型驱动分层增量折叠（`mNNNNN` 引用 + Tier 1–3 块谱系 + `decompress-to-file` 结合 `artifact://` + Fold Economics），经 `kiana-evals` 消融验证后再晋升默认，且不替代 `WorkStore`/`Facts` 权威账本与 `rg`/`lsp` 精确代码检索。

---

<a id="6-与透明驾驶舱及前后端协议的精确接口"></a>
## 6. 与透明驾驶舱及前后端协议的精确接口

在 [UI/UX 规格 §12](KIANA_UIUX_IDE_TUI_SPEC.md#12-工程细则local-daemon-httpws-协议与透明事件精确契约) 的 Local Daemon HTTP/WS 协议上增量补齐 3 组端点，确保 Desktop、TUI 与 CLI 共享同一套数据面：

| 分组 | 端点 / 事件 | 核心能力 |
|---|---|---|
| **动态模型管理** | `GET /api/v1/models`、`POST/PUT/DELETE /api/v1/providers/:id`、`POST /api/v1/providers/:id/discover`、`POST /api/v1/models/preflight` | 查看三层合并后的模型与覆写来源、增删改 Provider/模型与思考预算、一键拉取 `/v1/models`、一键连通与档位实测 |
| **Agent 角色与集群** | `GET/PUT/DELETE /api/v1/agents/:id`、`POST /api/v1/fleet/{spawn,send,patch,handoff,pause,resume,cancel}`、`GET /api/v1/fleet/tree`、`GET/POST /api/v1/tasks` | 角色 CRUD 热重载、动态启停/修改子代理、返回 Orca 风格层级树（模型/档位/工具/耗时/费用/审批状态）、共享任务板 |
| **动态工作流与 Charter** | `GET/PUT /api/v1/workflows/:id`、`POST /api/v1/workflows/:id/{run,patch_live,replay_node}`、`GET/PUT /api/v1/charters/:id` | 读取/编辑 `.kiana/workflows/*.yaml`、运行期热改图与节点检查点重跑、在透明驾驶舱查看并微调 PM 签发的 `RoleCharter` |
| **透明事件扩展** | `WS /events`: `fleet.tree_updated`、`workflow.node_updated`、`charter.issued`、`model.effort_applied` | 实时驱动顶部 Worker 胶囊、侧栏集群树/DAG 进度、角色卡详情以及真实发送档位回显（`requested → effective`） |

---

<a id="7-可判定验收标准maw-01--maw-12"></a>
## 7. 可判定验收标准（MAW-01 ~ MAW-12）

| 编号 | 验收维度 | 硬性可判定通过标准 |
|---|---|---|
| **MAW-01** | **增量 Patch 与逐条容错** | 在 `models.json` 仅写 2 个覆盖字段（`contextWindow` + `thinking.budgets`）即可生效；故意写坏其中 1 个模型条目时，仅该条报结构化告警，其余自定义与种子模型 100% 正常可用。 |
| **MAW-02** | **动态发现与可视化 CRUD** | 对本地 Ollama 或自定义 OpenAI-compatible 网关执行一键 `discover` 拉取真实模型列表，在 Desktop UI 与 TUI 中修改其思考档位与费率并运行 `preflight` 通过，无需重编译。 |
| **MAW-03** | **真 Ultra 线缆实证（Agent 模式）** | 在预算制与原生 effort 制模型上分别切换 `high` / `xhigh` / `max`（`Ultra`）：线缆层抓包确认发出的预算与参数严格阶梯递增、**不再折叠回 `high`**；选不支持档位时只保守向下钳制并在状态栏明示 `requested → effective`，零静默升档。 |
| **MAW-04** | **Work 模式 Ultra-Work 复合策略** | Work 模式下开启 `Ultra-Work` 后，PM 能对高难任务触发隔离 Worktree 并行方案探索 + 只读 Reviewer 交叉质询，并严格受单 Work 预算硬帽与 80% 预警约束；关闭时回退常规策略。 |
| **MAW-05** | **动态角色库与热编辑** | 创建/修改 `.kiana/agents/custom-reviewer.md`（绑定独立模型、只读权限与特定 Skills），不重启会话即被 `fleet.spawn` 识别并生效，兼容导入 `.claude/agents/*.md`。 |
| **MAW-06** | **Orca 风格 Worktree 集群与实时接管** | Agent 模式下同时拉起 3 个异构子代理（各自独立 Worktree），`fleet.list` 返回完整层级树与逐行模型/档位/工具/Token；对运行中子代理执行 `fleet.steer` / `fleet.patch`（换模型） / `fleet.handoff` / `fleet.cancel` 全部实机生效且无 Worktree 污染。 |
| **MAW-07** | **运行期动态可编辑工作流 DAG** | 运行包含 `agent → fleet → command → human_gate → loop` 的 YAML 工作流：在 `human_gate` 暂停态热插入一个 `reviewer` 节点并修改下游节点模型，升版 `graph_revision` 后继续跑完；人工制造某节点失败后执行 `replay_node`，验证上游已完成节点零重复执行。 |
| **MAW-08** | **Work → Agent 单一执行链路** | 追踪 Work 模式执行轨迹，确认 Master PM / Sub-PM 100% 通过共享 Agent Runtime（`fleet.*` / `workflow.*`）完成探索与编码，无第二套平行子代理执行器。 |
| **MAW-09** | **PMP 变更控制与双层锁 `RoleCharter`** | Master PM 签发 6 字段 `RoleCharter`（≤ 400 tokens）给 Builder；尝试在 Charter 中注入越权写路径、放宽工具或指示 Verifier 跳过测试时，宿主硬校验 100% 拒绝；Sub-PM 遇冻结接口冲突时发出 Change Request 而不私改接口。 |
| **MAW-10** | **7 层 System Prompt 缓存稳定性与输出语言** | 连续 5 轮对话（含主会话及 Work/Fleet）抓取发往模型的 System Prompt：`DYNAMIC_BOUNDARY` 以上字节哈希 100% 稳定不变（保住 KV-Cache），切换 `output_language` 不破坏静态前缀；动态区按角色/节点/规则/`<output_language>`（含 `auto`）动态编译；隐藏工具在 Prompt 中 0 出现。 |
| **MAW-11** | **双模式人格隔离回归** | 对同一精准改 Bug 指令在 Agent 模式运行（零无关重构、零擅自扩需求）；对开放架构题在 Work 模式运行（主动给出 ≥2 竞争方案并记录结构化决策卡、移交独立 Verifier 验收）。 |
| **MAW-12** | **Context X-Ray 白盒透视、缓存归因与许可合规** | Desktop Context X-Ray 与 TUI `/context inspect` 以 `en`/`zh-CN` 展示层 i18n 准确分段显示 7 层 System Prompt、Token 占比与 4 类 Cache Miss 归因，并可查看/微调活跃 `RoleCharter`；压缩摘要回归证实中文源语保持与旧指令不复燃；若复用 Orca（MIT）或 `billion-context`（MIT + 附加产品出处标注条款）代码片段，根 `NOTICE` 及用户可见文档/关于页归属完整且 0 上游品牌残留。 |
