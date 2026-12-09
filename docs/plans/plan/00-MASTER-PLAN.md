# Kiana 24 工作包总计划

> 版本：v1（2026-11-25）
> 输入：`/tmp/kplan/plan/WP01-config-single-source.md` … `WP24-work-productization.md`（24 份）、`/tmp/kplan/feature-gap/00-overview.md`、`/tmp/kplan/feature-gap/24-desktop-gui.md`
> 用途：把 24 个工作包编排成 7 个里程碑、可并行的施工轨道、可逐片派发给 codex 的任务与可判定的验收门。
> 约定：本文只做编排与门禁。每个 WP 的 AC 原文、可抄来源与切片细节以该 WP 文件为准；本文的 AC 编号一律指该文件内的编号。仓库根为 `/home/ctyun/code/kiana`。

> **当前施工顺序以 [ROADMAP.md](../ROADMAP.md) 为准。** 门 A1 解锁阶段 B 动态 Work，门 A2 与门 B 共同解锁 WP21。阶段 B 实施规格见 `WP-D0..D4-*.md`，动态设计裁决与 D7 延期边界见 [00-DYNAMIC-AMENDMENT.md](../design/work-design/00-DYNAMIC-AMENDMENT.md)，研究依据见 [动态 Work 架构调研](../../research/work-dynamic-architecture-survey.md)。下文保留 v1 历史编排。

---

## 1. 一页摘要

**目标**：把今天「成熟的执行内核 + 未接完的产品线 + 几个安全缺口」推进为「单一配置真源、安全接线完整、单 agent 工作流闭环、Work/多 agent 可被用户看见、对外 headless/SDK 契约冻结、桌面端可用、Work 可审计交付」的产品。

五条主线：

1. **一处定义、处处生效**：九层配置合并成为唯一读取路径，CLI/profile/env/热加载/诊断/迁移/回滚闭环（WP01-WP03）。
2. **安全与运行时不再静默失效**：权限规则统一解析、shell 超时、hooks 覆盖子代理、项目信任门、跨平台沙箱判定（WP04-WP08）。
3. **单 agent 工作流闭环**：plan/todo/AskUserQuestion、项目指令、记忆（WP09-WP11）。
4. **Work 与对外契约**：task 默认可用、Work 审批与事件投影、headless 单结果对象与 SDK（WP12-WP13）。
5. **产品面与桌面**：会话/命令/工具/MCP/模型/运维/集成，控制面协议，桌面 MVP 到 v1，Work 产品化（WP14-WP24）。

### 里程碑与工作量

| 里程碑 | 主题 | 包含 WP | codex 人日 | 串行累计 | 一句话出口 |
|---|---|---|---|---|---|
| M0 | 配置真源 | WP01 | 14 | 14 | 所有类型化键从合并层读取，迁移/回滚/ schema 可判定 |
| M1 | 配置产品面 | WP02、WP03 | 27.5 | 41.5 | `settings.local.json` 生效，`config explain` 报来源，热加载可用 |
| M2 | 安全与运行时 | WP04-WP08 | 71 | 112.5 | 规则、超时、子代理 hooks、信任、沙箱五处不再绕过 |
| M3 | 计划与上下文 | WP09-WP11 | 43.5 | 155 | plan 只读门禁闭环，指令与记忆可用 |
| M4 | Work 与 headless | WP12、WP13 | 43 | 198 | task 默认可用，单结果 JSON/SDK 契约冻结 |
| M5 | 会话、命令、工具、治理、模型、运维、集成 | WP14-WP20 | 136 | 334 | 用户每天摸到的表面全部可达且可诊断 |
| M6 | 控制面、桌面、产品化 | WP21-WP24 | 113.5 | 448.5 | `kiana-host` + 桌面端 + 审计包 + worktree 交付 |

### 总工期估算（codex 执行 + 人工评审）

| 项 | 值 | 说明 |
|---|---|---|
| codex 执行总量 | **448.5 人日** | 24 个 WP 切片估算之和（串行） |
| 关键路径 | **218.5 人日** | WP01→02→03→04→06→12→13→21→22→23；WP06 比 WP09 晚 6.5 天完成，是 M2 的中段瓶颈 |
| 人工评审与返工 | **80-100 人日** | Claude 抽检、里程碑演示、用户决策、返工；不含纯等待 |
| 总量 | **529-549 人日** | codex 执行 + 人工评审，不含外部等待 |
| 日历（基准） | **9-10 个月** | 3 路 codex 并行；WP06 与 WP23 内部各再拆 2 路；每工作日按 0.85 有效产出 |
| 日历（乐观 / 保守） | **7 / 12 个月** | 乐观：WP13/WP21 切片也并行、决策零等待；保守：macOS 真机、签名、发布源、MDM 标识等外部决策累计等待 4-6 周并伴随返工 |

估算假设：

- 切片人日是 codex 实现 + 自测的人日，不含人工评审；评审按 18%-22% 计入总量。
- WP23（61 人日）与 WP06（23 人日）是两处必须内部并行的瓶颈，否则日历会被单链拖长 2-3 个月。
- WP24 不在关键路径上（硬前置 WP14/12/15 最早在第 139 人日完成），应与 WP21-WP23 并行并在 M6 门前完成。
- 不含 `00-overview` 的 P2 长尾与 3 处长尾（2 处 P1、1 处配置 P9）；未覆盖部分逐项理由见 §9，且不落在 24 个 WP 的任何 AC 内。

---

## 2. 依赖 DAG

### 2.1 先分清三类依赖

24 份 WP 的依赖表混用了三种关系，直接当构建顺序会得到互相阻塞的环。本计划统一分三类：

- **H（构建前置）**：没有它的代码/API，本包无法编译或无法验证。进入施工 DAG。
- **I（接口冻结）**：只需要对方先冻结类型/字段/命令表形状，不需要整包完成。按「冻结批次」排期，不整包阻塞。
- **C（协调/验收）**：下游消费、联合 AC、端到端夹具。只在对应里程碑门联合验收，不进入施工 DAG。

判定口径：凡依赖表写「硬」但只涉及字段对齐、面板展示、帮助文案、e2e 夹具的，一律降为 I 或 C，并在该 WP 的 PR 中注明。降级清单见 2.4。

### 2.2 施工 DAG（ASCII）

```
关键路径（*，218.5 codex-人日）
WP01*(14) → WP02*(12.5) → WP03*(15) → WP04*(11) → WP06*(23) → WP12*(17.5)
      → WP13*(25.5) → WP21*(20) → WP22*(19) → WP23*(61)

轨 A 配置地基（串行）
WP01 → WP02 → WP03

轨 B 安全与运行时（WP03 后并行，WP04 是规则与门禁的汇合点）
WP03 → WP04 ─┬→ WP05
             ├→ WP06
             ├→ WP07
             └→ WP08

轨 C 工作流（WP04/05/07 后并行）
WP04 + WP05 → WP09 → WP12
WP07        → WP10
WP04        → WP11（先冻结 WP15-S1 命令表形状）

轨 D 广度（WP12/13 后并行）
WP12 → WP13 ─┬→ WP14
             ├→ WP15（按命令分片，尾随数据源）
             ├→ WP20
             └→ WP21（与 WP14/18 汇合）
WP04 → WP16；WP07 → WP17；WP01/02 → WP18
WP15 → WP19；WP14/12/15 → WP24

轨 E 桌面（唯一串行 GUI 链，WP21 为汇合点）
WP13 + WP12 + WP18 (+ WP14 接口) → WP21 → WP22 → WP23

轨 F 产品化（与轨 E 并行）
WP14 + WP12 + WP15 → WP24
```

### 2.3 关键路径与并行轨

**关键路径**：`WP01 → WP02 → WP03 → WP04 → WP06 → WP12 → WP13 → WP21 → WP22 → WP23` = 14+12.5+15+11+23+17.5+25.5+20+19+61 = **218.5 codex-人日**。

说明：

- WP09 在 69 人日完成，WP06 在 75.5 人日完成；WP12 同时需要两者，因此关键路径走 WP06 而不是 WP09。WP09 与 WP06 几乎同级，压缩 M2-M4 时应同时看这两条。
- 若把 WP21←WP14 的会话字段对齐当作 H 而不是 I，关键路径增加 16.5 人日（经 WP14），达到 235。本计划按接口冻结降为 I。
- WP23 的 61 人日占关键路径的 28%，是 M6 唯一的长尾；必须在 WP23 内部按协议/Work/checkpoint/fs/pty/设置页/发布拆成 2-3 条并行子线，否则 M6 无法在基准日历内完成。
- WP06 的 23 人日占 M2 的 32%，按「主会话 hook 管线」与「子代理 + 信任」两条子线并行，共享 `HookRuntime`。

**并行轨与开工条件**：

| 轨 | WP | 开工条件 | 并行度建议 |
|---|---|---|---|
| A 配置地基 | WP01-03 | 无 | 1 路串行（接口依次冻结） |
| B 安全运行时 | WP04-08 | WP03 合并 | 3-4 路（WP06、WP08 各占 1 路） |
| C 工作流 | WP09-11 | WP04 合并 + WP15-S1 冻结 | 3 路 |
| D 广度 | WP14-20 | WP12/13 合并（各命令按数据源尾随） | 4-5 路 |
| E 桌面 | WP21-23 | WP13/12/18 合并；WP21 为协议 owner | 1 路主链 + WP23 内部 2-3 路 |
| F 产品化 | WP24 | WP14/12/15 合并 | 1 路，与 E 并行 |

### 2.4 桌面轨如何与核心轨汇合

- **WP21 是唯一汇合点**：WP21 需要 WP13（`sessions.messages` 投影同源）、WP12（Work 只读与审批账本）、WP18（`auth.status`）、WP14（会话列表字段，I）。WP21 之前桌面端只能做不存在于交付物的 UI 骨架，WP22 明确不提前开工。
- **WP22 与 WP23 是顺序关系，不是互相依赖**：WP22 把 WP23 标为下游，WP23 把 WP22 标为硬依赖。WP22 结束时冻结 protocol v1（`protocol/manifest.json` + `protocol.d.ts` 的 v1 子集）；WP23 的 v2 只做增量并保持 v1 兼容（WP23-AC01）。
- **协议所有权**：WP21 是协议、错误码、方法命名与 daemon 只读约束的 owner；WP22 只实现 v1 子集；WP23 的 v2 变更必须与 WP21 owner 评审、更新 manifest 与 golden，不得另立一套协议。
- **桌面 MVP 证据**：WP22 的验收看「能审批、能取消、能恢复」，不看截图数量；M6 门以 `kiana-desktop --smoke`、`permission_card` 往返、SIGKILL 后 sidecar 重启为主证据（WP22-AC10/11/21/27）。

### 2.5 循环依赖与冻结批次

WP 文件里存在这些表级环（不是真环，是接口环）：

- `WP04 → WP15 → WP09 → WP04`：WP04-AC18 要权限面板，WP15 要 `/plan` 帮助，WP09 要 WP04 的只读门禁。
- `WP12 → WP15 → WP12`：WP12-AC31 要 `/agents` 面板，WP15-AC12 要 `/agents` 数据。
- `WP14 → WP15 → WP14`：WP14 要命令注册，WP15 要会话字段。
- `WP15 → WP19 → WP15`：WP15 要 `/usage` `/cost` 数据，WP19 要命令注册。
- `WP11 → WP15`：`/memory` 要命令表。

处理规则：**先冻结「提供接口」的切片，后做「消费接口」的整包**；联合 AC 放在里程碑门验收，不阻塞对方开工。

| 先落地（提供接口） | 冻结物 | 消费方 |
|---|---|---|
| WP01 | `MergedConfig` / 层来源 / 指纹 API、键注册表 | WP02-WP24 全部 |
| WP03 | 诊断通道、`ConfigChange` 事件、`config explain` JSON | WP04/05/06/07/08/09/11/15/19/21/24 |
| WP04-S1..S3 | `rule_parse` 单一入口、`RuleDiagnostic`、三种边界键 | WP09、WP11、WP15、WP16、WP21 |
| WP06-S1..S5 | `HookRuntime`、14 事件、`tool_use_id`/agent 身份 | WP12、WP21、WP13 |
| WP09-S1/S2 | `planning` 配置对象、`/plan` 命令形状 | WP12、WP15 |
| WP10-S1/S2 | 指令加载管线、`Settings::raw("instructions")`、诊断键 | WP15、WP12（子代理继承） |
| WP12 | Work 查询/生命周期 API、`WorkEventSink` 投影 | WP15、WP20、WP21、WP24 |
| WP13 | `AppMode`、`ResultObject` 键序、control_request 形状 | WP14、WP15、WP21 |
| WP15-S1 | `command_registry.rs` 能力表、`BUILTIN_SLASH_COMMANDS` 形状 | WP11、WP12、WP19、WP24 |
| WP21 | protocol v1/manifest/错误码 | WP22、WP23 |

---

## 3. 里程碑与验收门

每个门都是「可演示的端到端场景 + 预期 + 判定命令 + AC 对照」。AC 编号只引用该 WP 文件内已存在的条目；联合 AC 在 4.3 单列。

### M0 — 配置真源（WP01，14 codex-日）

**包含**：WP01（8 切片，22 AC）。

**演示步骤**

1. 临时 `agentDir` + 临时 cwd，项目受信；User 设 `theme=light`，Project 设 `theme=light`、`defaultModel=project-model`，Local 设 `theme=dark`、`defaultModel=local-model`。
2. 启动会话：`theme == "dark"`、`defaultModel == "local-model"`，`origin("theme") == Local`（WP01-AC01）。
3. 构造 v0 `settings.json`，首次启动迁移到 v1 并生成备份；第二次启动不再改动（幂等）；`kiana config rollback` 后文件字节与迁移前一致（WP01-AC12/AC13/AC15）。
4. 枚举所有类型化键：每个 getter 都读合并结果；Builtin 预填且指纹稳定；CliFlag/Session 层进入指纹；会话消费同一份 `MergedConfig`（WP01-AC04/AC05/AC09/AC11）。
5. 生成器输出与提交的 `schemas/settings.schema.json` 逐字节相等；schema 覆盖全部键且默认值与 Builtin 一致（WP01-AC18/AC19）。

**预期**：以上 5 条全部成立；未受信项目下 Project/Local 不生效且写入被拒（WP01-AC02）。

**判定命令**

```bash
cargo nextest run -p kiana-config -E 'test(local_scope_typed_keys_are_effective) | test(untrusted_project_ignores_project_and_local_layers)'
cargo nextest run -p kiana-config
cargo run -p kiana-config --bin kiana-settings-schema -- --out /tmp/settings.schema.json
cmp /tmp/settings.schema.json schemas/settings.schema.json
```

**AC 对照**：WP01-AC01/02/04/05/09/11/12/13/15/18/19/22。

### M1 — 配置产品面（WP02、WP03，27.5 codex-日）

**包含**：WP02（6 切片，20 AC，12.5 人日）、WP03（8 切片，28 AC，15 人日）。累计依赖 M0。

**演示步骤（用户示例门）**

1. 在受信项目的 `settings.local.json` 写 `{"theme":"dark"}`，启动会话：主题为 dark（WP01-AC01 的累计验证）。
2. 执行 `kiana config explain theme --json`：`origin == "local"`、`value == "dark"`、`layers` 恰好 9 层且按优先级升序、`fingerprint` 形如 `sha256:<64hex>`（WP03-AC15）。
3. `kiana --settings ./override.json`、`kiana --config theme=light`、`kiana --profile <name>`（含 `profiles.extends` 链）分别生效；`--no-config` 关闭全部配置层；非法输入 exit 1/2 且无部分应用（WP02-AC01/AC03/AC05/AC08/AC17）。
4. 外部修改 `settings.local.json`：250 ms 内只产生一个 `ConfigChange`，会话主题热更新；`kiana config set` 的内部写 5 s 内不再触发；审计 `<agentDir>/audit/config.jsonl`（默认 `~/.kiana/agent/audit/config.jsonl`）每条写入为脱敏记录且文件权限 0600（WP03-AC17/AC19/AC20/AC23）。
5. `kiana config set theme dark --scope project --approve` 原子写；带过期指纹时返回 `config_conflict`；`kiana config validate --json` 对未知键给拼写建议（WP03-AC02/AC07/AC10/AC12）。
6. 诊断与 schema：`kiana doctor --json` 的 `.config.layers` 恰好 9 层、顺序与优先级一致、`applied=false` 只给被拒层、未知键诊断落在 `layers[project].diagnostics`、`config.fingerprint` 是原始层聚合指纹且不触发迁移；`kiana config schema --json` 含全部 59 个已知键 + 14 个额外键、两次输出逐字节相同、`--out` 失败不留半截文件（WP03-AC25/AC27）。
7. 环境与兼容面：EffectiveEnv 的 origin/模板/超时/掩码正确且构建前后不污染进程环境；旧 settings fixture 与旧 v3 session 无需迁移即可加载、去掉新 flag 后指纹回到基线；`--help` golden 含 5 个新 flag 且 `-c` 仍是 `--continue`；headless 下权限 deny 带 reason、命令不执行、stdout 无 ANSI（WP02-AC10/16/17/19）。
8. 命名与路径诊断：`kiana --help` 的 `--use-theme`/`--permission-mode` 行写明等价键与优先级；把设置放到 `~/.kiana/settings.json` 且 `<agentDir>/settings.json` 另有值时，生效值来自 `<agentDir>`，`kiana doctor --json` 出现 `config-file-misplaced` 告警且退出码 0（WP02-AC20/WP03-AC28）。

**预期**：第 2 步的 JSON 与 WP03-AC15 的通过判据逐字段一致；第 4/5 步无 `.snap.new`、无明文凭据；第 6 步两次 schema 输出 `cmp` 相同、doctor 层级视图 9 层齐全；第 7 步进程环境前后一致、旧 fixture 字节不变；第 8 步生效值来自 `<agentDir>` 且 `config-file-misplaced` 告警出现、退出码 0。

**判定命令**

```bash
kiana config explain theme --json | jq -e '.key=="theme" and .origin=="local" and .value=="dark" and (.layers|length)==9 and (.fingerprint|test("^sha256:[0-9a-f]{64}$"))'
kiana config validate --json; echo "exit=$?"
kiana doctor --json | jq -e '(.config.layers|length)==9 and .config.layers[6].source=="local"'
kiana config schema --json > /tmp/s1.json && kiana config schema --json > /tmp/s2.json && cmp /tmp/s1.json /tmp/s2.json
stat -c '%a' "${KIANA_CODING_AGENT_DIR:-$HOME/.kiana/agent}/audit/config.jsonl"
cargo nextest run -p kiana-config -E 'test(explain_reports_schema_effective_value_and_layers) | test(debounces_burst_into_single_change) | test(appends_redacted_record_for_each_config_mutation)'
cargo nextest run -p kiana-config --test settings_env
cargo nextest run -p kiana-coding-agent -E 'test(doctor_json_includes_config_layer_view) | test(schema_json_is_deterministic_and_complete)'
cargo nextest run -p kiana-coding-agent --test config_cli --test config_headless
cargo nextest run -p kiana-config -p kiana-coding-agent
```

**AC 对照**：WP01-AC01；WP02-AC01/03/05/08/10/16/17/19/20；WP03-AC02/07/10/12/15/17/19/20/23/25/27/28。

### M2 — 安全与运行时（WP04-WP08，71 codex-日）

**包含**：WP04（7 切片，28 AC，11 人日）、WP05（9 切片，19 AC，11.5 人日）、WP06（12 切片，37 AC，23 人日）、WP07（8 切片，27 AC，9.5 人日）、WP08（9 切片，30 AC，16 人日）。

**演示步骤**

1. 在临时项目 settings 写 `Bash(git status:*)`、`Read(./src/**)`、`WebFetch(domain:example.com)`，再写一条非法规则 `Bash(git status:*`：`git status` 不询问直接放行；`git push` 走询问；非法规则产生 `RuleDiagnostic` 且按「deny/ask 降级为 tool-wide、allow 只丢弃」fail-closed（WP04-AC01/02/06/13/14/15/19）。
2. bash 不传超时：默认 120 s；显式 700000 ms 被拒并提示上限 600000；`shell.maxOutputChars` 截断；输出经 `kiana-json` 字节稳定（WP05-AC01/04/05/13/17）。不绑定 UI 的 headless 会话跑同一工具：无 panic、无 “UI not bound”、无诊断时 `details == None`，且 `kiana-session` 不依赖 `kiana-interactive`（WP05-AC19）。
3. 子代理执行 bash：`PreToolUse`/`PostToolUse` 都触发，`tool_use_id` 等于 `ToolCall.id`，带 agent 身份；deny 能阻断；`allowManagedHooksOnly` 只跑 Managed（修现状 bug）；未知 `hookTrust` 内容处于 pending 门控（WP06-AC03/09/10/12/18/26/27/28/30）。headless 下 hook 正常执行且字段齐全；未批准的 project hook fail-closed、产生 pendingApproval 诊断、会话仍 exit 0；`/hooks` 不注册到 headless 命令表（WP06-AC33）。
4. 未受信仓库的 `.kiana/agents/x.md` 不加载且不运行；`--approve` 后加载；损坏的 `trust.json` 启动中止；headless 只打一行 warning 且 stdout 干净（WP07-AC01/05/06/15/16/19/27）。
5. 沙箱：`sandbox.mode=read-only|workspace-write` 与 `backend` 类型化键生效；macOS 产出 Seatbelt profile golden；Linux 走 bwrap/Landlock；不支持的后端显式失败不降级；`kiana doctor --json` 与 `/sandbox` 结论一致（WP08-AC01/06/10/15/20/28/29）。
6. 边界键：`blockReadsOutsideWorkingDirectories`、`blockWritesOutsideWorkingDirectories`、`denyInsteadOfPrompting` 分别生效（WP04-AC20/21/23）。
7. 崩溃恢复：settings 目录同时有合法 `settings.json` 与遗留 `settings.json.tmp*` 时用主文件、忽略临时文件、再保存后不留临时文件；主文件被截断为非法 JSON 时 `SettingsStore::load` 返回带路径的 typed error，会话初始化失败且不执行任何 `hooksRequireApproval=true` 的 hook（WP06-AC36）。

**预期**：第 1 步三条命令的放行/询问/拒绝与规则语料一致；第 3 步子代理无绕过；第 4 步未受信项目零加载；第 5 步无平台静默降级。

**判定命令**

```bash
kiana --settings /tmp/perm.json -p "run: git status"
cargo nextest run -p kiana-permissions -p kiana-sandbox -p kiana-tools
cargo nextest run -p kiana-session -E 'test(/subagent_.*hook|hook_.*subagent/)'
cargo nextest run -p kiana-session -E 'test(headless_shell_smoke) | test(hooks_run_in_headless_session) | test(unapproved_hook_is_skipped_in_headless)'
cargo nextest run -p kiana-config -E 'binary(hook_trust_settings)'
cargo nextest run -p kiana-session -E 'binary(hooks_trust_wiring)'
kiana doctor --json | jq -e '.checks[] | select(.name=="sandbox")'
rg -n "current_dir" crates/kiana-permissions/src   # 必须 0 命中（WP04-AC26）
```

**AC 对照**：WP04-AC01/02/06/13/14/15/19/20/21/23/26；WP05-AC01/04/05/13/17/19；WP06-AC03/09/10/12/18/26/27/28/30/33/36；WP07-AC01/05/06/15/16/19/27；WP08-AC01/06/10/15/20/28/29/30。
**联合 AC（不在本门判定，见 4.3）**：WP04-AC18、WP06-AC31/32、WP07-AC25、WP08-AC24/26。

### M3 — 计划与上下文（WP09-WP11，43.5 codex-日）

**包含**：WP09（9 切片，32 AC，16 人日）、WP10（9 切片，38 AC，13 人日）、WP11（9 切片，17 AC，14.5 人日）。

**演示步骤**

1. 临时 git 仓库执行 `kiana --plan -p "把 foo.rs 重命名为 bar.rs"`：生成计划文件（`<agentDir>/plans/` 合法根内）；模型尝试 Edit/Bash 写入被拒；退出后 `git status --porcelain` 为空（WP09-AC13/18）。
2. TUI 中 Shift+Tab 进入 plan；提交任务；`ExitPlanMode` 三选项菜单（accept/accept-and-clear/reject）；accept 后编辑放行；拒绝或 TTL 过期保持 plan 模式且审批事实 first-wins（WP09-AC12/15/16/25）。
3. `update_plan`/`TodoWrite`/`EnterPlanMode`/`ExitPlanMode`/`AskUserQuestion` 五个工具按暴露矩阵出现；`/todos`、`/plan` 五子命令可用；压缩后 `## Plan` 段带步骤且被 pruning 保护（WP09-AC06/10/27/28/29）。
4. 指令配置与加载：空/未知 `instructions` 块取默认值，类型错误字段逐个回落默认并各出一条 `Invalid instructions.{key} value; using default` Warning，解析不 panic（WP10-AC01）。项目内 `AGENTS.md` + `@import` + 子目录指令：系统提示包含转义后的 `<project_instructions>`；超 `maxBytes` 截断并出诊断；子目录 `read` 成功后按需注入一次；子代理继承且 `omit_claude_md` 例外；`/init` 写文件；`/context` 显示预算与来源；`/reload` 资源面板出现 `Instruction issues` 段、修复后消失；print/headless 下 `/context` 输出 `Context Usage`/`Instruction Files (1)`、`/context foo` 退出 1、`/init` 模板进入 prompt，面板命令请求数为 0（WP10-AC09/12/18/22/24/27/31/36）。
5. 开启 `memory.autoExtract`：`memory` 设置解析的默认值/上限钳制与 `--memory`/`--no-memory` 后者覆盖前者、`--help` golden 同步（WP11-AC01）；对受保护路径的自动提取走到批准/可信门并落 topic 文件；引擎 Deny 优先于 auto-approve；`/memory status|list|show|audit` 与 `kiana memory list --json` 可用；kill -9 后无半写文件；并发写者持锁时 100 ms 超时返回 `LockTimeout`、`MEMORY.md`/`topics/`/`state/` 字节不变（审计可新增 rejected）、drop 锁后 `apply` 成功、CLI `kiana memory rebuild` exit 1 且 stderr 含 `memory lock timed out after`（WP11-AC03/04/05/08/10/13/16/17）。

**预期**：第 1 步 plan 期间零写入；第 2 步拒绝路径不改变 `git status`；第 4 步子目录指令只注入一次、`/reload` 诊断可恢复且面板命令零模型请求；第 5 步无权限层关闭导致的静默 Deny、锁超时零业务写入。

**判定命令**

```bash
# 执行 WP09-AC31 的自动 e2e 与 tmux 手工脚本
git status --porcelain          # plan 阶段必须为空
cargo nextest run -p kiana-session -p kiana-tools -p kiana-memory -p kiana-interactive
cargo nextest run -p kiana-resources -E 'test(instructions_config_defaults_and_tolerance)'
cargo nextest run -p kiana-interactive -E 'test(instruction_diagnostics_appear_in_loaded_resources)'
cargo nextest run -p kiana-coding-agent -E 'test(print_mode_context_and_init_paths) | test(memory_rebuild_reports_lock_timeout)'
cargo nextest run -p kiana-session -E 'test(memory_settings_precedence_and_mapping) | test(memory_explicit_options_win_over_settings)'
cargo nextest run -p kiana-memory -E 'test(write_lock_timeout)'
kiana memory list --json | jq -e 'type=="array"'
```

**AC 对照**：WP09-AC04/06/10/12/13/15/16/18/25/27/28/29/31；WP10-AC01/09/12/18/22/24/27/31/36；WP11-AC01/03/04/05/08/10/13/16/17。
**联合 AC**：WP09-AC27/28（`/todos` `/plan` 注册）、WP10-AC24/25/26（`/init`）、WP10-AC27/28（`/context`）、WP11-AC08（`/memory`）与 WP15 联合，见 4.3。

### M4 — Work 与 headless（WP12、WP13，43 codex-日）

**包含**：WP12（10 切片，33 AC，17.5 人日）、WP13（16 切片，53 AC，25.5 人日）。

**演示步骤**

1. 新建交互会话：`task` 默认在工具池；给一个带 `acceptance_criteria` 的两文件重构任务，子代理运行，审批卡出现；批准后 Run 继续并真正执行，拒绝后 Work 失败、工具不执行、留收据；`/agents` 列出定义（WP12-AC01/03/11/12/13/15/31）。
2. Work 事件投影：`WorkEventSink` 生产投影序列单调、非落盘；RPC/print 线协议投影字节稳定；sink 生命周期安全（WP12-AC17/18/19）。
3. `kiana -p --output-format json "reply ok"`：只输出单个 result 对象，固定键序，`totalTokens` 整数无 `.0`；成功/预算/中止/错误的 subtype/is_error/stop_reason/退出码矩阵精确；`--output-format stream-json` 与 `--input-format stream-json` 可用；`--json-schema` 走 StructuredOutput 并在 5 次内重试（WP13-AC01/08/09/10/11/23/25/26）。
4. `--permission-prompt-tool stdio` 允许/拒绝；MCP 权限工具用现有 fixture 验证 allow/deny 与隐藏（WP13-AC30/32/35/36；WP17 治理在 M5 复验）。
5. `-o/--output-last-message` 写最后一条消息；SDK 子进程 NDJSON 查询/事件/权限回调/中断可用（WP13-AC42/46/48/49）。运行中 kill -9：不写 result 行、session 最多最后一行不完整、`--resume` 丢弃尾行并继续、`-o` 保持旧内容、SDK 子进程被 `wait` 回收（WP13-AC51）；会话格式版本常量不变、不含 schema/StructuredOutput 状态字段、legacy fixture 可加载并继续（WP13-AC53）。
6. 控制面工具：`task_send` 的 steer/follow_up 与默认模式、`task_wait` 的 success/timeout/not_found 与 `timeout_ms` 边界、`task_interrupt` 取消并清挂起审批、`task_resume` 8 条既有拒绝文案 + 成功时 `resumedFrom`/`attempts+1`；子代理工具池不含 `task` + 4 个控制工具，子代理调用 `task_send` 返回 unknown tool 且父注册表/任务记录不变（WP12-AC20/22/23/24/33）。

**预期**：第 3 步的 result 与 golden 逐字节一致；第 1 步审批卡无 args 泄漏到事件/日志（见 4.4）；第 4 步 MCP 用现有 fixture，不依赖 WP17 的治理实现；第 5 步 resume 后消息数等于崩溃前完整记录数；第 6 步子代理无越级。

**判定命令**

```bash
kiana -p --output-format json "reply ok" | jq -e '.subtype=="success" and .is_error==false'
cargo nextest run -p kiana-headless-protocol -E 'test(/result_.*exact|result_key_order/)'
cargo nextest run -p kiana-coding-agent -E 'test(/result_error_exit_codes|result_stop_reason_matrix/)'
cargo nextest run -p kiana-sdk
cargo nextest run -p kiana-session -E 'test(/work_event|task_approval|task_send|task_wait|task_interrupt|task_resume|subagent_tool_pool_excludes_task_family/)'
cargo nextest run -p kiana-session -E 'test(/truncated_session_tail|session_format_rollback/)'
cargo nextest run -p kiana-coding-agent -E 'test(/kill9_session_recovery/)'
cargo nextest run -p kiana-sdk -E 'test(/sdk_child_killed/)'
```

**AC 对照**：WP12-AC01/03/11/12/13/15/17/18/19/20/22/23/24/31/33；WP13-AC01/08/09/10/11/23/25/26/30/32/35/36/42/46/48/49/51/53。
**联合 AC**：WP12-AC31 与 WP15-AC12（`/agents`）联合；WP13-AC45-50（SDK 文档）由 M4 门独立判定。

### M5 — 会话、命令、工具、治理、模型、运维、集成（WP14-WP20，136 codex-日）

**包含**：WP14（9 切片，21 AC，16.5 人日）、WP15（13 切片，20 AC，20.5 人日）、WP16（14 切片，24 AC，23 人日）、WP17（10 切片，29 AC，16.5 人日）、WP18（9 切片，43 AC，16 人日）、WP19（15 切片，36 AC，25.5 人日）、WP20（12 切片，21 AC，18 人日）。

**场景 A：会话与命令表面**

1. 交互会话产生 checkpoint（仅 Interactive 默认开，headless/SDK/exec 不被默认值重开）：`/rewind`（或 `/checkpoint`）四选一恢复；`/undo` 再撤回；`/restore list|<sha>`；`/side`；`kiana sessions list|doctor|repair`；retention dry-run 默认不删（WP14-AC04/05/08/09/10/11/13/17/20）。
2. `/help` 显示 25→38 个内建命令；`/status` `/cost` `/usage` `/context` `/doctor` `/autocompact` `/init` `/review` `/agents` `/skills` `/hooks` `/theme` 可用；headless 文本命令 exit 0，未实现命令 exit 2；`/mcp` 仍由扩展拥有并保留 fallback（WP15-AC01/02/03/04/05/06/07/08/09/10/11/12/19）。
3. 队列批量出队、粘贴折叠与缓存、剪贴板图片 `[Image #n]`、diff 高亮默认关、statusLine 与 terminalTitle 模板生效（WP15-AC13/15/16/17/18/20）。

**场景 B：工具、治理、模型、运维、集成**

4. `read` 文本行号 `N\t`、PDF `pages`（默认 20/次，>10 需显式）、notebook、重复读占位符；`lsp` hover/定义；`find` mtime 降序；`web_fetch` HTML→MD、缓存、10 MiB 上限、域名规则拦截；`apply_patch` 类型化门（WP16-AC01/02/05/06/07/08/13/16/19/21）。
5. `mcp.local.json` 按项目规范路径生效；项目 server 需批准；非交互 fail-closed；`--no-mcp` 不构成绕过；`mcp list` 脱敏、日志脱敏、`!command` 与 stdio 共用白名单；`systemPromptSections` 的 null 删除；header 里的 `!cmd` 失败时错误只含 `<command>` 占位与脱敏 stderr、不回显 `Authorization`/命令行（WP17-AC01/03/09/11/13/17/18/19/20/21/22/25）。
6. 连续 3 次 529/overloaded → 切到 `fallbackModels` 下一候选，清洗 thinking 签名、丢弃半成品、告警、不污染持久化模型；`/fast` 三态与 429 冷却；`textVerbosity` 仅 openai-responses/codex-responses；`alwaysThinkingEnabled` 钳制；`auth status|login|logout`（WP18-AC15/17/21/22/23/35）。
7. OTel 三信号独立解析、30 s 周期恰好一次、队列有界与丢弃计数、单信号失败隔离；`/stats` 与 `kiana stats --json` 同字节；`kiana update --self` 的 SHA256SUMS/原子替换/回滚/锁（签名与发布源按 7.2 决策）；`/release-notes`（WP19-AC01/05/06/07/21/22/23/31/33）。
8. `/ide status|connect|disconnect`、`ide_diagnostics`、openDiff 接受/拒绝/降级、`git_status`/`git_diff`、`/review --scope --effort --gate`、`/security-review`、`/commit`、`/pr`、`/worktree create|list|remove`（WP20-AC01/02/04/05/06/08/09/10/11/12/13）。

**预期**：场景 A 的第 1 步恢复后代码与对话都到选定提交；第 2 步命令清单与能力表一致；场景 B 第 5 步无明文密钥；第 6 步回退链可观测且可复现；第 7 步 OTLP body 由 `kiana-json` 生成；第 8 步 review gate 能翻转 Work 状态。

**判定命令**

```bash
kiana -p "/help"; kiana -p "/usage"; echo "exit=$?"
kiana sessions list --json
kiana memory list --json
kiana mcp list --json
kiana stats --json | jq -e 'type=="object"'
cargo nextest run -p kiana-config --test resolve_config_value -E 'test(config_value_error_does_not_echo_shell_command)'
kiana auth status --json
cargo nextest run -p kiana-session -p kiana-core -p kiana-tools -p kiana-builtin-extensions -p kiana-ai -p kiana-telemetry -p kiana-coding-agent
```

**AC 对照**：WP14-AC04/05/08/09/10/11/13/17/20；WP15-AC01/02/03/04/05/06/07/08/09/10/11/12/13/15/16/17/18/19/20；WP16-AC01/02/05/06/07/08/13/16/19/21；WP17-AC01/03/09/11/13/17/18/19/20/21/22/25；WP18-AC15/17/21/22/23/35；WP19-AC01/05/06/07/21/22/23/31/33；WP20-AC01/02/04/05/06/08/09/10/11/12/13。
**联合 AC**：见 4.3（`/rewind`、`/help`、`/init`、`/context`、`/agents`、`/hooks`、`/mcp`、`/stats`、`/worktree` 等命令的注册归 WP15，行为归各自 WP）。

### M6 — 控制面、桌面、产品化（WP21-WP24，113.5 codex-日）

**包含**：WP21（11 切片，26 AC，20 人日）、WP22（10 切片，34 AC，19 人日）、WP23（31 切片，33 AC，61 人日）、WP24（9 切片，38 AC，13.5 人日）。

**场景 A：控制面与桌面**

1. `kiana-host --mode host` 首行 `hello`：返回 `protocol:1`、`server.name:"kiana-host"`、limits 精确；未 hello 先调方法返回 `E_HELLO_REQUIRED`；重复 hello 返回 `E_ALREADY_INITIALIZED`；版本不兼容返回 `E_PROTOCOL_VERSION` 并退出（WP21-AC02）。
2. `sessions.list/get/messages` 只读；`sessions.prompt` 流式与取消；`permission_card` 往返、TTL 600 s、first-wins、晚到决定不覆盖；`ui.request/respond_ui`；`work.*` 只读；`config.*` 白名单写入与 `config.changed`；`auth.status` 不泄凭据（WP21-AC06/09/10/11/12/13/14/15）。
3. 订阅 + seq：kill -9 后重启，`subscribe{since}` 补发无空洞；daemon `POST /rpc` 在无 `--serve-allow-writes` 时 403 `E_WRITES_DISABLED`；配对码 5 分钟单次、cookie 30 天 HttpOnly、拒绝通配/非回环（WP21-AC07/08/16/18/19/21）。安全不变量：无 `Access-Control-Allow-Origin: *`、token/cookie 常量时间比较、哨兵值在协议帧/stderr/错误 message 中 0 命中、`E_INTERNAL` 固定 `"internal error"`；并发背压：慢订阅者不阻塞主 turn、双客户端 seq 各自完整、第 65 个在途请求 `E_BUSY`、10k 事件补放不丢帧或明确报 `E_SEQ_GAP`（WP21-AC24/25）。
4. 桌面 MVP：`kiana-desktop --smoke` 输出 `{"ok":true,"sidecar":"ready","sessions":N}`；打开工作区、会话侧栏、流式对话、工具卡、内联审批卡、停止、模型/思考/权限设置、Work 只读；审批 `args` 不出现在事件/日志/stderr/host://event/崩溃报告/快照；permission_card 三态解析 fail-closed：scope 不在 `alwaysScopes`、旧键名 `kind`、畸形 `value` 一律 `None` 且 stderr 恰一行 `kiana-rpc: invalid permission_card choice`（WP22-AC01/02/10/11/12/21/25/27/28/30/32/33/34）。
5. 桌面 v1：协议 v2 协商与 v1 兼容；`session.snapshot`/`events.replay`；Work 写操作与生命周期审计；checkpoint list/diff/restore（跳过用户改动并回滚）；`fs.list/read/write` jail + `expectedSha256` + 原子写；`kiana-pty` 终端无孤儿；MCP/记忆/扩展设置页；updater 签名/拒绝降级/回滚，安装失败时版本文件未变、暂存目录清理、可重试（WP23-AC01/02/03/06/09/12/15/17/18/21/22/27/30/31/33）。

**场景 B：Work 产品化**

6. `kiana work list --json`、`show`、`check`：离线验收文件族；`tests_passed` 不可判定；证据门 fail-closed；`--ci` 单行 JSON；未知会话无副作用；活会话受保护；`/work` 面板列表面板 + 详情（workId/状态/objective 截断、runCount/证据数/验收状态），所有按键只读、不调用写 API 且会话与账本 hash 不变；headless 裸 `/work` 与 `/work list` 输出不变（WP24-AC01/02/03/04/05/07/08/11/12/13/14）。
7. `kiana work audit <id> --stdout` 连续两次逐字节相同，信封为 `{"bundleVersion":1,"digest":"<64hex>","payload":"<canonical kiana-json>"}`，payload 无绝对路径/时间/hostname；`python3 scripts/check_work_audit.py --json` exit 0（WP24-AC15/16/17/18/19/33）。
8. `kiana worktree create fix --json` 输出 `{path,branch:"kiana-worktree-fix",created:true,repoRoot}`，二次执行 `created:false` 且不复位已有修改；`--worktree=fix` 启动复用同一路径，脏工作区可携带，信任继承，`--resume × --worktree` 拒绝；`kiana worktree list/remove` 与孤儿清扫 fail-closed（WP24-AC20/21/22/23/24/25/26/37）。
9. `managed-settings.d/*.json` 基础文件先、词典序、后者胜、坏文件诊断不阻断；macOS plist / Windows 注册表首源生效；`kiana doctor` 可见（WP24-AC27/28/29/30/31/32）。

**预期**：第 1/3 步的 host 日志可被另一进程逐行解析且无 stdout 噪声、安全扫描 0 命中、慢订阅者不阻塞主 turn；第 4 步审批 `args` 零泄露且畸形 permission_card 不落决定；第 5 步安装失败可回滚；第 6 步 `/work` 面板零写调用；第 7 步审计包两次 `cmp` 相同；第 8 步 worktree 无污染主工作区；第 9 步 MDM 标识按 7.2 决策固化。

**判定命令**

```bash
printf '%s\n' '{"v":1,"id":"c-1","method":"hello","params":{"clientInfo":{"name":"t","version":"0"},"protocol":{"min":1,"max":1}}}' | kiana-host --mode host
cargo nextest run -p kiana-rpc-print -E 'test(host_protocol_hello) | test(protocol_v2_negotiation) | test(web_security_invariants) | test(host_backpressure)'
env -u DISPLAY -u WAYLAND_DISPLAY KIANA_DESKTOP_HOST_BIN=<kiana-rpc> kiana-desktop --smoke
kiana work audit <work-id> --stdout > /tmp/a.json && kiana work audit <work-id> --stdout > /tmp/b.json && cmp /tmp/a.json /tmp/b.json
python3 scripts/check_work_audit.py --json /tmp/a.json
kiana worktree create fix --json | jq -e '.branch=="kiana-worktree-fix" and .created==true' && kiana --worktree=fix -p "reply ok" && git worktree list | grep kiana-worktree
cargo nextest run -p kiana-desktop-core -p kiana-rpc-print -p kiana-host
cargo nextest run --manifest-path desktop/Cargo.toml -p kiana-desktop -E 'test(update_install_failure_rolls_back)'
```

**AC 对照**：WP21-AC01/02/03/05/06/07/08/09/10/11/12/13/14/15/16/18/19/21/24/25；WP22-AC01/02/05/10/11/12/21/25/27/28/30/32/33/34；WP23-AC01/02/03/06/09/12/15/17/18/21/22/27/30/31/33；WP24-AC01/02/03/04/05/07/08/11/12/13/14/15/16/17/18/19/20/21/24/25/26/27/28/29/30/31/33/37。

---

## 4. 全局完成定义（DoD）与抽检

### 4.1 每个切片必须全绿

```bash
# 1. 编译
cargo check -p <crate>
# 2. 先确认测试存在，避免空过滤集"假绿"
cargo nextest list -p <crate> -E '<filter>' | tail -n +2 | wc -l   # 必须 > 0
# 3. 目标测试
cargo nextest run -p <crate> -E '<filter>'
# 4. 静态检查（不新增 warning，基线在开工前记录）
cargo clippy -p <crate> --all-targets
# 5. 格式只许校验，禁止修改
cargo fmt --check -p <crate>
# 6. 空白与范围
git diff --check
git status --porcelain
```

额外要求：

- 跨 crate 改动：`cargo check -p <crate>` 覆盖不到时跑 `cargo check --workspace`。
- 新依赖：同步 `ARCHITECTURE.md` 附录 A，版本精确 pin；不升级既有依赖。
- 快照：`*.snap` 审阅后提交；`*.snap.new` 计为失败；不得用 `INSTA_UPDATE=always` 绕过审阅。
- 文档：改变行为/协议/键位的切片必须更新对应 `docs/`、`spec/` 或 `ARCHITECTURE.md`；协议变更必须更新 `protocol/manifest.json` 与 `protocol.d.ts`。
- 安全：审批卡 `args` 可能含密钥，只允许进 UI；不得进 `AgentSessionEvent`、日志、stderr、`host://event`、崩溃报告、测试快照。
- 不修改 `reference_project/`；不修改任务未列出的文件/crate；不顺手重构；不改 `[profile.test] debug = 0`。

### 4.2 里程碑级 DoD

```bash
df -h .                                  # 全量测试前确认磁盘余量
cargo build -p kiana-env
cargo nextest run --workspace --profile ci
```

已知时序 flake 最多重试两次并记录 `FLAKY`；不得通过删除/跳过测试变绿。里程碑门的演示脚本必须可重复执行，且不依赖本机 `~/.kiana`、`/etc/kiana` 或宿主环境变量。

`desktop/` 是独立 cargo workspace（根 `Cargo.toml` 将其 exclude），根 `cargo nextest run --workspace` 不覆盖它：M6 起另跑 `cargo nextest run --manifest-path desktop/Cargo.toml` 与 `pnpm -C desktop test`（或 `pnpm -C desktop exec vitest run`）；`pnpm -C desktop e2e` 按 WP23-AC33 用 `xvfb-run -a`。`crates/kiana-host` 是根 workspace 成员，随 `--workspace` 一起跑。

### 4.3 联合 AC 的归属（去重）

有些 AC 横跨两个 WP，必须指定 owner，否则双方都以为自己实现了：

| 联合 AC | 行为 owner | 注册/展示 owner | 验收门 |
|---|---|---|---|
| `/permissions` 面板（WP04-AC18） | WP04（诊断与去重） | WP15（命令与面板） | M5 |
| `/hooks` 面板与信任写回（WP06-AC31/32） | WP06（内容与写回） | WP15（注册） | M5 |
| `/sandbox` 面板（WP08-AC26） | WP08（解析与文案） | WP15（注册） | M5 |
| `/todos`、`/plan` 子命令（WP09-AC27/28） | WP09（状态机） | WP15（命令表） | M5 |
| `/init`（WP10-AC24/25/26 与 WP15-AC10） | WP10（模板、写文件、权限） | WP15（命令元数据与 print 分发） | M3 行为 + M5 注册 |
| `/context`（WP10-AC27/28 与 WP15-AC07） | WP10（上下文明细） | WP15（命令与格式） | M3 行为 + M5 格式 |
| `/memory`（WP11-AC08） | WP11（状态机与输出） | WP15（注册表） | M3 行为 + M5 注册 |
| `/agents`（WP12-AC31 与 WP15-AC12） | WP12（定义与来源） | WP15（面板注册） | M5 |
| `/rewind` `/undo` `/restore`（WP14-AC10/11） | WP14（恢复事务） | WP15（命令注册） | M5 |
| `/review`（WP20-AC08 与 WP15-AC11） | WP20（reviewer 与 gate） | WP15（注册） | M5 |
| `/mcp`（WP15 与 WP17） | WP17（配置模型与 CLI） | 扩展优先，WP15 fallback | M5 |
| `/work`（WP24-AC07） | WP24（只读面板） | WP15（`PANEL_COMMANDS`） | M6 |
| `protocol` v2（WP21 与 WP23-AC01） | WP21（manifest/错误码 owner） | WP23（v2 增量） | M6 |

规则：每个联合 AC 在拆分时只允许一个 owner 写测试；另一方只写「消费方契约测试」。PR 报告必须注明联合 AC 的 owner 与对端 WP。

### 4.4 Claude 抽检方法（只评审，不改代码）

1. **真绿检查**：对每个切片重跑 `cargo nextest list`，确认过滤集非空；对比 AC 表与实际测试名，随机抽 3 条读测试体，识别同义反复（只断言常量、只调用实现、无负例）。
2. **负例优先**：100% 重跑 fail-closed/权限/信任/超时/崩溃恢复类 AC；至少 20% 重跑正例 AC。
3. **不变量 grep**：按 WP 列出的静态不变量逐条执行，例如 `rg -n "current_dir" crates/kiana-permissions/src` 必须 0 命中；新增协议/落盘代码中 `serde_json::to_string|to_value` 必须 0 命中；审批路径中 `args` 不得进日志/事件/快照。
4. **字节金样**：检查 `git diff --stat -- '*.snap'`；确认 `.snap.new` 为零；对 result/审计/配置 JSON 抽查 `kiana-json` 键序与数字格式。
5. **变异抽检**：对关键 AC（规则匹配、fail-closed、seq、审计 digest）做一次一行变异，确认测试变红后立即还原；不变红视为测试无效。
6. **范围检查**：`git diff --name-only` 与任务声明文件清单比对；`Cargo.toml`/`Cargo.lock` 出现未登记变更直接打回。
7. **端到端**：每个里程碑门在干净临时仓库跑一遍，不依赖开发者的本机状态；M6 另跑 `--smoke` 与 host 协议往返。
8. **报告核对**：codex 报告的「AC→测试→判据」表与代码逐条对照，抽样 3 条复跑命令，确认退出码与输出。

---

## 5. 抄写规则

### 5.1 总政策

- **可抄范围**：`/home/ctyun/code/kiana/reference_project/` 下所有参照项目均可抄。用户 2026-11-25 决定：不做禁抄项/许可证筛查（含 ClaudeCode、BSL 等），「能抄就抄」。
- **记录事实，不做门槛**：许可证只作 `THIRD_PARTY`/PR 描述的事实记录，不作为取舍条件；ClaudeCode 仓库无 LICENSE 文件（`package.json` 指向缺失的 `LICENSE.md`）这一事实记录即可。
- **抄行为，不抄结构**：ADR-016 已取消 TS 溯源约束。允许按 Kiana 的 crate 边界重写、拆分、合并；不要求文件一一对应，也不需要保留 `TS 源：...` 注释。
- **每个切片必须写来源对照**：`reference_project/<project>/<path>:<line/symbol>` → 落到哪个文件、改了什么（类型、序列化、错误语义、平台差异）。没有来源对照的移植视为未完成。
- **禁止整包搬运**：不抄构建系统、包管理器、Electron/Node IPC、生成代码、测试密钥/夹具、许可证头之外的元数据；不把 Node/Electron 运行时依赖带进 Rust workspace。
- **本地优先**：只用本地 `reference_project/`，不联网拉取；DeepSeek Harness 只有公开文档、无本地代码，只借其信息架构（会话/任务/审阅），不抄实现。

### 5.2 来源速查表

| 参照项目 | 本地路径 | 主要抄写点（WP） | 事实记录 |
|---|---|---|---|
| ClaudeCode | `reference_project/ClaudeCode/` | 配置分层/schema、hooks、权限括号语法、MCP、headless、命令面板、项目指令、Work 产品化（WP01-21、WP24） | 无 LICENSE 文件；按用户决定仍可抄 |
| codex | `reference_project/codex/codex-rs/` | Seatbelt profile、app-server 协议、shell/exec、PTY、沙箱、headless（WP04/05/08/13/21/23） | Apache-2.0 |
| qwen-code | `reference_project/qwen-code/` | 桌面 Tauri sidecar/冒烟、SDK/命令、Work 审计（WP13/16/22/24） | Apache-2.0 |
| opencode | `reference_project/opencode/` | 审批/权限状态机、session UI、Rust service spawn（WP04/14/21/22/23） | MIT |
| oh-my-pi | `reference_project/oh-my-pi/` | JSONL 客户端/帧、web 工具（WP16/20/22） | MIT |
| goose | `reference_project/goose/` | Tauri 桌面 UI、配置/更新、输入框组件（WP14/15/19/22） | Apache-2.0 |
| cline | `reference_project/cline/` | Tauri 2 壳、单实例（WP22） | Apache-2.0 |
| gemini-cli | `reference_project/gemini-cli/` | 命令/TUI、配置、sandbox 细节（WP01/03/06/15/20） | 按来源表记录 |
| hermes-agent | `reference_project/hermes-agent/` | 会话/检查点细节（WP14/21） | 按来源表记录 |
| kilocode | `reference_project/kilocode/` | Work/审计/产品化（WP24） | 按来源表记录 |

桌面端的具体来源以 WP22 的来源表为准：qwen-code 提供 sidecar 进程组/无窗口/健康检查与消息列表虚拟滚动；opencode 提供审批状态机与 dock 按钮顺序；codex 提供「方法名即 tag、id 配对、未知方法不崩溃」的形状；goose 提供输入框；cline 提供 Tauri builder/单实例；oh-my-pi 提供 Rust JSONL 客户端结构。前端版本按 WP22 固定（React 19.2.4、Vite 5.4.21、Vitest 3.2.7、TypeScript 5.8.3、Tauri 2.12.4/tauri-build 2.7.3），不用 `^`。

### 5.3 TS/Node → Rust 翻译要点

| 参照实现习惯 | Kiana 做法 | 备注 |
|---|---|---|
| `JSON.stringify` / `JSON.parse` | `kiana-json`：`js_object::stringify`、`stringify_pretty`、`js_parse::parse` | 禁止用 `serde_json` 写磁盘/协议/模型 JSON；`sort_js_keys` 仅用于需要 canonical 的场景 |
| 数字格式（`1` vs `1.0`、大整数） | `format_js_number` | result/token/统计类 JSON 必须走同一格式 |
| 对象键序 | 协议/审计用 canonical 排序；settings 写回按插入序用 `stringify_pretty` | 已落盘字节是契约，改格式必须版本化迁移 |
| `undefined` / `null` | `Option`；层内 `null` 删除该键 | WP01-AC07；MCP `systemPromptSections` 的 null=delete |
| `Map` / `Set` | 需要序列化顺序时用 `IndexMap`；纯集合用 `BTreeSet` | 不要用 `HashMap` 生成输出 |
| `async/await` + `Promise.all` | 单线程 `LocalSet` + `spawn_local`；`!Send`/`Rc`/`RefCell` 是设计使然 | 禁止把会话状态改成多线程；后台阻塞放到已有进程/任务机制 |
| `AbortController` / `AbortSignal` | `CancellationToken` 沿调用链显式传递 | 禁止用轮询或超时替代取消语义 |
| Node `fs` 原子写 | `kiana-config::atomic_file::write_atomic` + 明确 mode | settings.local 0600；仓库内新 mcp.json 0644（WP17） |
| `zod`/手写校验 | serde + 类型化诊断（`RuleDiagnostic`、`StrictDiagnostic`） | 未知键 Levenshtein<=2 建议；非法规则 fail-closed |
| `path.resolve` / 相对路径 | `PathBuf` + 工作区根 + `PathGlob`（`ignore 0.4.33`） | 不依赖进程 cwd；`rg current_dir` 必须 0 命中于权限 crate |
| glob / 匹配 | `ignore` crate 的 gitignore 语义 | 与 Claude 规则语料逐条对照 |
| `Buffer` / 编码 | bytes + `encoding_rs`/BOM 处理 | 二进制拒绝、显式编码、截断诊断 |
| `child_process` | `tokio::process` + 进程组（Unix `process_group(0)`+`libc::kill(-pid)`；Windows Job Object） | 终端/sidecar 无孤儿；stdout/stderr 分离 |
| 异常抛出 | `Result<_, E>` + 稳定错误码 | 协议错误码不得随手改；错误码变更走版本化 |
| `process.env` | `EffectiveEnv` 分类（A/B/Selector/Credential）+ 掩码 | 项目源不能影响模型认证；env 注入有拒绝名单 |
| 时间/超时 | 注入 `Clock`/`Sleeper`；真实 sleep <=1 s | 禁止 `tokio test-util`（Cargo.toml 已 pin） |
| TUI 宽度/ANSI | 现有 ratatui/unicode-width 设施 | 不移植 Node 的 ANSI/终端探测；保持既有 footer golden |
| 前端 React 状态 | 桌面 UI 保持 TS/React，核心只暴露协议 | Tauri IPC 只传 `String`；不把业务逻辑放进前端 |

---

## 6. codex 派发提示词模板

### 6.1 派发粒度

- **一次只派一个切片**（WPxx-Sn），最多一个 WP 连续派发；不把两个 WP 混在一次 codex 运行里。
- 同一 crate/同一文件同一时间只允许一个 codex 实例；并行只发生在不同 crate 或明确划分的文件块。
- 每个 WP 的第一个切片必须先产出「接口 + 测试清单 + golden」，评审通过后再派后续切片。
- 报告写在最终消息，不新增计划外的 Markdown 文件。

### 6.2 模板（复制即用）

````text
你是 codex，执行 Kiana 的一个切片任务。

【仓库】/home/ctyun/code/kiana（当前分支：<branch>）
【目标】实现 <WPxx-Sn>：<一句话>
【必读】
- /tmp/kplan/plan/<WPxx-....md> 的「<切片 S n>」「验收条件」「可抄来源」三节
- /home/ctyun/code/kiana/CLAUDE.md
- /home/ctyun/code/kiana/ARCHITECTURE.md 的 §4（共享约定）与附录 A（依赖）
【抄写来源】reference_project/<project>/<path>:<line/symbol>；说明改了什么（类型/序列化/错误语义/平台差异）
【落点】只允许修改以下文件：<新增文件列表 + 修改文件列表>。不得触碰其他 crate/文件。
【验收】实现 <WPxx-ACaa .. ACbb>。逐条给出：AC 编号、测试文件::测试名、机器可判定的判据。
【硬约束】
1. 磁盘/模型/协议 JSON 一律走 kiana-json（stringify / stringify_pretty / format_js_number / sort_js_keys），不得用 serde_json 序列化。
2. 单线程 LocalSet；!Send/Rc/RefCell 是设计使然，不得改成多线程。
3. 取消用 CancellationToken 沿调用链传递；不得用轮询/超时替代。
4. 不升级依赖；新增依赖先改 ARCHITECTURE.md 附录 A，并在此报告说明。
5. 只允许 cargo fmt --check；禁止运行 cargo fmt 修改文件；禁止整文件重排。
6. 快照：*.snap 提交、*.snap.new 必须审阅；不得留下 .snap.new。
7. 不修改 reference_project/；不修改任务未列出的文件；不顺手重构。
8. 审批卡 args 可能含密钥：只允许进 UI，不得写入事件/日志/stderr/host://event/崩溃报告/测试快照。
9. 不提交、不推送，除非派发者明确要求。
【流程】
1) 先输出文件级计划 + AC→测试清单（不要写代码）
2) 实现
3) 跑自检
4) 按下面格式报告
【自检】
cargo check -p <crate>
cargo nextest list -p <crate> -E '<filter>' | tail -n +2 | wc -l   # 必须 > 0
cargo nextest run -p <crate> -E '<filter>'
cargo clippy -p <crate> --all-targets
cargo fmt --check -p <crate>
git diff --check
git status --porcelain
【报告格式】
## <WPxx-Sn>
1. 变更文件（绝对路径）
2. AC → 测试名 → 判据（表）
3. 运行过的命令、退出码、关键输出（不要粘贴大段 diff）
4. 失败/重试/flake 记录
5. 未完成、偏离、风险（标注需要人类决策的项）
6. 来源对照（抄自哪个文件/函数，改了什么）
禁止：写计划外的 md 报告、改版本号、改 CI、改 [profile.test]、删除/跳过测试、伪造测试通过。
````

### 6.3 填充示例（WP05-S1）

````text
【目标】实现 WP05-S1：`shell.*` 设置解析、默认值、旧键别名与写回。
【必读】/tmp/kplan/plan/WP05-shell-runtime.md 的 S1、WP05-AC01/AC02/AC03、来源表。
【抄写来源】reference_project/ClaudeCode/src/utils/shell/*、reference_project/codex/codex-rs/core/src/shell*（按 WP05 来源表逐条记录）。
【落点】crates/kiana-config/src/settings/schema.rs、crates/kiana-config/src/settings/migrations.rs、crates/kiana-tools/src/bash.rs（仅配置读取）、crates/kiana-config/tests/shell_settings.rs（新建）。
【验收】WP05-AC01/AC02/AC03：默认值 commandPrefix=""、login=false、persistCwd=true、defaultTimeoutMs=120000、maxTimeoutMs=600000、maxOutputChars=30000、snapshot.enabled=false、snapshot.timeoutMs=10000；`shellPath`/`shellCommandPrefix` 一次性迁移并生成 `settings.json.pre-shell-migration.bak`；跨字段非法组合给诊断且不写盘。
【硬约束】按 6.2；settings 写回用 stringify_pretty 保持插入序。
【自检】cargo nextest run -p kiana-config -E 'test(shell_)'
````

### 6.4 派发顺序（第一批）

1. WP01-S1..S3（合并 API + 迁移骨架 + schema 生成器）→ 评审冻结。
2. WP02-S1/S2（`--config`/`--settings` 解析）与 WP03-S1/S2（运行时校验/诊断）并行。
3. WP04-S1..S3（规则解析单一入口）与 WP05-S1（shell 配置）并行；WP07-S1（触发资源）可同期。
4. 之后按轨 B/C 推进；WP13 与 WP21 的协议形状在 M4 前共同评审一次。

---

## 7. 合并去重后的风险与开放问题

### 7.1 风险与处置

| # | 风险/问题 | 影响 WP | 处置 | 决策 |
|---|---|---|---|---|
| R1 | 依赖表混用 H/I/C，存在表级环，直接按「硬依赖」排期会互相阻塞 | 全部，尤其 WP04/09/12/14/15/19 | 用 2.1 的三分类与 2.5 的冻结批次；联合 AC 只在门验收；PR 注明降级理由 | 内部（架构 owner 确认） |
| R2 | WP23 61 人日、WP06 23 人日是单链瓶颈 | WP23、WP06 | WP23 按协议/Work/checkpoint/fs/pty/设置页/发布拆 2-3 条并行子线；WP06 按主会话/子代理+信任拆 2 条；共享接口先冻结 | 内部 |
| R3 | 审批卡 `args` 可能含密钥而泄漏到事件/日志/快照 | WP12/21/22/23 | 硬规则（4.1）；测试加扫描；`PermissionCardRequest` 的 args 只进 UI；stderr 非法选择只打印 choice/scope 字面量 | 已定（无例外） |
| R4 | 协议所有权分裂：WP21 v1/v2、WP22 v1 子集、WP23 v2 增量 | WP21/22/23 | `protocol/manifest.json` + `protocol.d.ts` 唯一真源；CI `git diff --exit-code -- protocol/`；WP23 v2 必须 WP21 owner 评审 | 内部 |
| R5 | `kiana-json` 与「插入序」冲突导致字节金样争议 | WP05、WP17、WP19、WP24 | 按场景分工：settings 写回用 `stringify_pretty` 插入序；协议/审计/结果对象用 canonical；每个字节金样在 AC 中写明依据 | 已定 |
| R6 | `kiana work` 退出码 2 与现有 auth `invalid_state` 冲突 | WP24、WP03/18 | 二选一：auth invalid_state 改 1，或保留 2 并在 `WORK-OPERATIONS.md` 明确例外；不得两套语义并存 | **需用户决策** |
| R7 | MDM 标识一旦发布不可更改 | WP24 | 确认 macOS 偏好域与 Windows 注册表键（计划占位 `com.kiana.agent`、`HKLM\SOFTWARE\Policies\Kiana`） | **需用户决策** |
| R8 | macOS 真机/CI、桌面签名与公证、更新签名 | WP08/22/23 | 明确 CI 硬件与证书；无真机时把 AC 标为人工验收并记录证据；签名失败必须拒绝安装 | **需用户决策** |
| R9 | 自更新与 SDK 发布策略（更新源、是否允许未签名、npm 离线/构建机） | WP13/19/22 | 先冻结「更新源 + 签名 + 回滚」三件事；npm 侧确认离线镜像与 lock 策略 | **需用户决策** |
| R10 | Linux keyring 依赖（`secret-tool`/libsecret） | WP18 | 允许依赖则 auto 默认；不允许则 auto 降级 file 并一次性告警；keyring 显式模式不可用是硬错误 | **需用户决策** |
| R11 | `--serve-allow-remote` 的 TLS/配对与回环限制 | WP21 | 默认拒绝非回环；若开放远程，必须 TLS + 配对 + Origin 校验；不在 MVP 内 | **需用户决策** |
| R12 | `/init` 写 `AGENTS.md` 还是 `CLAUDE.md` | WP10/15 | 建议默认 `AGENTS.md`，保留 `CLAUDE.md` 作为兼容候选；写入前显示目标路径 | **需用户决策** |
| R13 | 非交互 MCP 项目 server 批准 | WP17 | 默认 fail-closed；是否提供显式 allow 开关（settings 或 flag） | **需用户决策** |
| R14 | 面板/错误文案语言不统一 | WP08/15/22 | 建议 JSON 字段与错误码英文、TUI 文案中文、golden 固定；`/sandbox` 输出按 WP08 保持英文 | **需用户决策** |
| R15 | headless result 对象字段是否收窄/承诺稳定 | WP13 | 先按 AC0.3 冻结；对外承诺前确认是否裁剪字段；任何裁剪都走版本化 | **需用户决策** |
| R16 | `/context`、statusLine、Work 面板多 owner | WP10/12/15/19/24 | 单一数据源：WP10 指令报告、WP19 `OpsStatusSnapshot`、WP12 Work 账本；WP15 只注册与格式化；WP24 只读消费 | 内部 |
| R17 | 企业 drop-in 与 MDM 归口 | WP01/24 | 唯一装配点 `load_session_config_layers`；WP24 只加来源与诊断；不在各 crate 重复读配置 | 内部 |
| R18 | 会话 JSONL 与 host-events 的保留期/清理互相踩 | WP14/21 | WP14 owner 会话目录与 GC；WP21 host-events 独立子目录，明确保留策略与 SIGKILL 恢复；不得互删 | 内部 |
| R19 | 依赖与 workspace 边界 | WP13/22/23 | 新 crate 登记 ARCHITECTURE 附录 A；desktop 的 tauri 不进根 workspace；`kiana-desktop-core` 只用白名单依赖；禁止依赖 `kiana-session` | 已定 |
| R20 | 估算不确定性（44% 工作量集中在 M5+M6） | 全部 | 每个 WP 首切片先做接口与 golden；里程碑门不过则回退一个 WP，不压缩测试；每两周重估一次 | 管理 |
| R21 | `kiana-host` 命名撞车：WP21 在 `kiana-coding-agent` 内新增同名二进制，WP23 新建 `crates/kiana-host` crate（fs/terminal 服务）；`-p kiana-host` 与 `kiana-host --mode host` 指两个东西，安装产物可能互相覆盖 | WP21/23 | 首个切片冻结：新 crate 只提供库目标、不产出名为 `kiana-host` 的 `[[bin]]`（服务由 sidecar 链接），或改用 `kiana-host-services` 包名；测试命令显式区分包名与二进制 target；CI 用 `cargo metadata` 断言全 workspace 只有一个 `kiana-host` bin target | 内部（首切片确认） |

### 7.2 需用户决策清单（按截止时间排序）

1. **R7 MDM 标识**：在 WP24-S8 开工前确认（发布后不可改）。
2. **R6 `work` 退出码 2**：在 WP24-S1 开工前确认（影响 CLI 契约与文档）。
3. **R12 `/init` 目标文件**：在 WP10-S7 开工前确认。
4. **R13 非交互 MCP 批准开关**：在 WP17-S4 开工前确认。
5. **R10 Linux keyring**：在 WP18-S1 开工前确认。
6. **R11 远程绑定/TLS**：在 WP21-S8 开工前确认。
7. **R8 macOS 真机/签名**：在 WP08-S6 与 WP22-S8 开工前确认。
8. **R9 更新源/SDK 发布/npm 离线**：在 WP19-S6 与 WP22-S1 开工前确认。
9. **R15 result 字段承诺**：在 WP13-S3 冻结 golden 前确认。
10. **R14 文案语言**：在 M1 前确认，避免后期 golden 大面积返工。

---

## 8. WP 索引

| WP | 标题 | AC 数 | 切片数 | 依赖 | 主要抄写来源 | 文件 |
|---|---|---|---|---|---|---|
| WP01 | 配置单一真源 | 22 | 8 | 无 | codex、ClaudeCode、gemini-cli、goose | `/tmp/kplan/plan/WP01-config-single-source.md` |
| WP02 | 配置 CLI、profiles 与环境 | 20 | 6 | 硬: WP01 | codex、ClaudeCode、gemini-cli | `/tmp/kplan/plan/WP02-config-cli-profiles-env.md` |
| WP03 | 配置诊断与热加载 | 28 | 8 | 硬: WP01、WP02 | ClaudeCode、codex | `/tmp/kplan/plan/WP03-config-diagnostics-hotreload.md` |
| WP04 | 权限规则统一解析 | 28 | 7 | 硬: WP01/02/03/05；接口: WP07/15 | codex、ClaudeCode、opencode、gemini-cli | `/tmp/kplan/plan/WP04-permission-rules.md` |
| WP05 | shell 运行时 | 19 | 9 | 硬: WP01/02/03；接口: WP04/06/08 | ClaudeCode、codex、gemini-cli、goose | `/tmp/kplan/plan/WP05-shell-runtime.md` |
| WP06 | hooks 全链路 | 37 | 12 | 硬: WP01/03/04/07；接口: WP12/15/21 | codex、ClaudeCode、qwen-code | `/tmp/kplan/plan/WP06-hooks.md` |
| WP07 | 项目信任门 | 27 | 8 | 硬: WP01；接口: WP03/10/12/17 | codex、ClaudeCode、gemini-cli、qwen-code | `/tmp/kplan/plan/WP07-project-trust.md` |
| WP08 | 沙箱 | 30 | 9 | 硬: WP01/02/03/04；接口: WP05/06/07/12/15/17 | codex、ClaudeCode、gemini-cli、qwen-code | `/tmp/kplan/plan/WP08-sandbox.md` |
| WP09 | 计划模式、todo、AskUserQuestion | 32 | 9 | 硬: WP01/02/03/04/05；接口: WP13/15 | codex、ClaudeCode、cline | `/tmp/kplan/plan/WP09-plan-todo-ask.md` |
| WP10 | 项目指令 | 38 | 9 | 硬: WP01/02/03/07；接口: WP05/15 | ClaudeCode、codex、goose、opencode | `/tmp/kplan/plan/WP10-project-instructions.md` |
| WP11 | 记忆 | 17 | 9 | 硬: WP01/02/04；接口: WP15-S1、WP03/13 | codex、ClaudeCode、gemini-cli | `/tmp/kplan/plan/WP11-memory.md` |
| WP12 | Work 与多代理 | 33 | 10 | 硬: WP01/03/04/06/07/09；接口: WP13/15/17/21 | codex、ClaudeCode | `/tmp/kplan/plan/WP12-work-multiagent.md` |
| WP13 | headless 与 SDK | 53 | 16 | 硬: WP01/02/04/06；接口: WP17/20/21、WP12 | ClaudeCode、codex、goose、qwen-code | `/tmp/kplan/plan/WP13-headless-sdk.md` |
| WP14 | 会话检查点与管理 | 21 | 9 | 硬: WP13；接口: WP01/02/15/19 | ClaudeCode、codex、opencode、hermes-agent | `/tmp/kplan/plan/WP14-sessions-checkpoint.md` |
| WP15 | 命令与 TUI | 20 | 13 | 硬: WP01-S1 注册表；接口: WP03/06/07/09/12/13/14/17/19 | ClaudeCode、codex、gemini-cli | `/tmp/kplan/plan/WP15-commands-tui.md` |
| WP16 | 工具、web 与媒体 | 24 | 14 | 硬: WP01/04；接口: WP17/18 | ClaudeCode、qwen-code、oh-my-pi、opencode、codex | `/tmp/kplan/plan/WP16-tools-web-media.md` |
| WP17 | MCP 治理 | 29 | 10 | 硬: WP01/03/07；接口: WP04/08/13/15/21 | ClaudeCode、codex、gemini-cli、opencode | `/tmp/kplan/plan/WP17-mcp-governance.md` |
| WP18 | 模型与认证 | 43 | 9 | 硬: WP01/02 | codex、ClaudeCode、goose | `/tmp/kplan/plan/WP18-models-auth.md` |
| WP19 | 运维、遥测与更新 | 36 | 15 | 硬: WP01/03；接口: WP15/22 | codex、ClaudeCode、goose | `/tmp/kplan/plan/WP19-ops-telemetry.md` |
| WP20 | IDE/Git/review 集成 | 21 | 12 | 硬: WP01/03/05/06/08/12；接口: WP15/19 | ClaudeCode、codex、oh-my-pi、gemini-cli | `/tmp/kplan/plan/WP20-integrations.md` |
| WP21 | 控制面协议 | 26 | 11 | 硬: WP01/02/03/04/07/12/13/18；接口: WP14 | codex、opencode、ClaudeCode、goose | `/tmp/kplan/plan/WP21-control-plane-protocol.md` |
| WP22 | 桌面 MVP | 34 | 10 | 硬: WP21；接口: WP03/12/14/18；协调: WP01/07 | qwen-code、opencode、codex、goose、oh-my-pi、cline | `/tmp/kplan/plan/WP22-desktop-mvp.md` |
| WP23 | 桌面 v1 | 33 | 31 | 硬: WP22/21/14/12/17/11/01/03/07；接口: WP04/08/20 | codex、qwen-code、opencode、ClaudeCode、goose | `/tmp/kplan/plan/WP23-desktop-v1.md` |
| WP24 | Work 产品化 | 38 | 9 | 硬: WP14/12/15/01/03；接口: WP07/21/22/23 | ClaudeCode、codex、qwen-code、kilocode | `/tmp/kplan/plan/WP24-work-productization.md` |

合计：24 个 WP，709 条 AC，263 个切片，448.5 codex 人日。

---

## 9. 明确不做（排除清单与理由）

> 本清单是 `01-COVERAGE.md` 中「缺失」与「部分」条目的计划侧落点。从本清单移出任何一项，必须先由用户决策，再在对应 WP 补 AC 与切片、同步 §2/§3/§8，最后删除本行；只改 `01-COVERAGE.md` 视为计划失效。

### 9.1 P2 整项不做（10 项）

| 原条目（`00-overview` P2） | 不做的理由 | 未来入口 |
|---|---|---|
| 会话内定时任务：`/loop` + CronCreate/List/Delete + ScheduleWakeup | 已有宿主级 cron（`kiana-coding-agent/src/cron`）；会话内调度需要跨重启的持久队列、错过触发的补偿语义，且模型重复调用已可近似定时行为。状态面大、收益低。 | WP14 会话管理扩展 |
| 跨会话消息：SendMessage 寻址、ListAgents、crossSessionInbound | 需要会话注册表与跨进程投递，属于 daemon/多客户端语义。会话内子代理控制已由 WP12-AC20–25（task_send/wait/interrupt/resume）覆盖，本项明确不等同。 | WP21 控制面 v2 |
| Agent Teams：队友邮箱、共享任务列表、teammateMode | `00-overview` 已判定其依赖控制面/任务状态；本计划只到 WP12 的声明式 stage，Work 写操作与 daemon 均在 v1 之后。 | 另立 WP（Work v2） |
| Remote Control：云端/移动端接管本机会话 | 涉及配对、中继、端到端密钥与账号体系；本地 `--serve` 的 SSE/WS/REST 保留（WP21-AC16–20），不做云端/移动端接管。 | 产品化立项 |
| 动态 Workflow 工具：模型写脚本编排子代理 | 需要 rquickjs 沙箱内的长期运行时、脚本级权限/审计与取消语义；WP12 只做声明式 stage 顺序执行。 | WP12 扩展（依赖 rquickjs 治理） |
| shell 补全生成 `kiana completion` | 纯 CLI 糖，无任何工作流依赖；`--help` 已可作为手工补全来源。 | WP02 扩展 |
| 模型侧通知/文件/结束/等待 MCP 工具 | OSC 9 通知在 TUI 已有实现但不暴露给模型；把文件/结束/等待交给模型会扩大权限面与审计成本。 | WP16 工具面扩展 |
| memory 增强：主题检索、跨项目共享、冲突合并 UI | 单机 scope 已可用（topic + audit）；跨项目共享破坏 scope 隔离，需要新权限模型；检索收益在数据量小时不可测。 | WP11 扩展 |
| 独立验收器与虚拟模型路由 UI | `verify_work` 只复核证据，独立复跑需要第二套执行沙箱；虚拟路由内部已可用（WP18-AC14–20 fallback），UI 属 v1 之后。 | WP24 / WP18 扩展 |
| 插件市场与签名分发 | 需要托管服务、密钥托管与信任链；本计划只做扩展启用/禁用（WP23-AC27）与既有包安装。 | 分发产品化立项 |

### 9.2 P2 部分不做（2 项，其余已覆盖）

| 原条目 | 已覆盖 | 不做的部分与理由 |
|---|---|---|
| 企业面：`managed-settings.d`、MDM、companyAnnouncements | WP24-AC27–32：drop-in 枚举/合并顺序、非法 drop-in 不阻断、优先级与策略、macOS/Windows MDM、Linux 无 MDM | `companyAnnouncements`：企业公告是运营文案推送，需要签名源与展示位，与策略锁定/审计无因果关系；等真实客户要求再做，入口 WP24。 |
| 显示类长尾键：spinnerVerbs、verbose/viewMode、reasoning 三态、file_opener、review_model、paste burst | paste burst → WP15-AC15/16；reasoning 三态 → WP18-AC31–33 | `spinnerVerbs`、`verbose/viewMode`、`file_opener`、`review_model`：纯外观/编辑器偏好，不影响任何契约；逐项加键会扩大 schema 与快照面。将来按需在 WP03 schema 增键，不单独立 AC。 |

### 9.3 其它长尾（P1 两处、配置 P9 一处）

| 原条目 | 已覆盖 | 不做的部分与理由 |
|---|---|---|
| P1-10 TUI 输入/渲染 | WP15-AC13–19：队列批量出队、附件归属、粘贴折叠/持久化、图片粘贴、diff、主题 | 「渲染性能」量化基线：`05-tui-render.md` 未给可复现指标；凭空定阈值会制造 flaky 测试。桌面端万条消息滚动由 WP22-AC32 以 DOM 行数/最长任务度量；TUI 侧待真实卡顿报告后用人工基准补 AC。 |
| P1-13 子代理控制面 | WP12-AC20–25：task_send（steer/follow_up）、task_wait、task_interrupt、task_resume、同族激活 | 「暂停」：需要冻结单个子代理运行时并保持工具/审批栈可恢复；LocalSet + rquickjs 下无安全挂起点。以 interrupt+resume（WP12-AC23/24）替代，语义是取消后重建而非原地暂停。 |
| 配置 P9 别名/旧键散落 | `shellPath`/`shellCommandPrefix` → WP05-AC02；弃用键告警 → WP03-AC06 | `httpProxy`/`cacheWarming`/`skills`/`queueMode`/`websockets` 的跨命名空间自动迁移：只读取 + 告警，不静默重写。它们分属 WP18/WP19/WP03/WP21，重写会改变落盘字节与回滚路径；在各自 WP 的下一个迁移版本再做。 |

### 9.4 memory 缺陷 5：不做自由 Markdown 解析

| 原条目（`01-memory.md` 现在的问题 5） | 决策 | 替代与未来 |
|---|---|---|
| MEMORY.md 是严格机器格式，手工加一行说明就判整文件损坏，整个 scope 加载失败，与 Claude Code 的自由 Markdown 体验差距大 | 维持严格格式（format v1，`<!-- kiana-memory-format: 1 -->`）。索引重建、审计与回滚依赖逐行可解析；放宽解析会让损坏文件静默半加载，违背 fail-closed。 | 手工编辑走 WP11-AC09 `/memory edit`（结构化校验 + 往返）；旧数据字节由 WP11-AC14 锁定。若确需自由格式，必须设计 format v2 迁移（备份、回滚、双向转换），另立 WP。 |

---

## 附：本计划的维护规则

- 任何 WP 的 AC 增删、切片重排、依赖变化，先更新该 WP 文件，再同步本文件的第 2、3、8 节；涉及排除项时同步第 9 节；不同步视为计划失效。
- 里程碑门只认「演示 + 命令 + AC 编号」；不接受「测试大体通过」「行为一致」这类描述。
- 用户决策项（7.2）未确认时，对应 WP 可先做不受影响的前置切片，但不得冻结对外契约（退出码、MDM 标识、result 字段、协议 v2）。
- 每个里程碑结束后做一次 2 天回顾：重估下一里程碑人日、更新关键路径、确认并行轨是否有空转。
