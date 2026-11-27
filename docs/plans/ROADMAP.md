# Kiana 路线图：Agent 增强 → Work → TUI → Desktop

> 状态基线：`f089dba`（2026-11-27）。本文把 `plan/` 的 24 个 WP、`design/work-design/`
> 的 D0–D6 与 `plan/v2/` 的五份 v2 规格串成一条施工主线。**施工顺序以本文为准**；
> 主计划仍是工程细节、AC 与工时的来源。

## 0. 一页结论

- 原 24 WP 计划（709 AC / 263 切片 / 448.5 codex 日）**原样做完只达到 Codex 对等，
  不能证明 Work 模式**。原因不是 WP 质量，而是目标不同：前者优化单 Agent 循环，
  后者要证明四组权威拆分在真实任务上有效（见 `design/work-design/00-OVERVIEW.md`）。
- 因此顺序不是“24 WP 做完再加 Work”，而是：
  **A Agent 增强 → B Work（D0 先行、WP12 重写）→ C TUI（协议 v3 先行）→ D Desktop（v2 硬链）**。
- 五个 WP 的交互语义已被 v2 取代：WP15 / WP21 / WP22 / WP23 / WP24。
  Work 的领域语义以 work-design 为准；v1 WP 与它冲突处按“逐项衔接”改造。
- 关键路径（v1 口径）约 218.5 codex 日；加入 D0–D6 与 v2 重拆后，真实工期会显著更长。
  所有数字都是规划估算，不是承诺；D0 完成后用 pilot 重新校准。

**当前下一刀**：WP03-S7b（config 应用层 + session 订阅与信任门）→ S7c（interactive 主题刷新）→ S8（doctor 层级视图）；
随后按第 2 节的 A2–A12 顺序推进。

## 1. 主线图

```
A  Agent 增强
   WP01 ✅ → WP02 ✅ → WP03 🚧 → WP05 → WP04 → WP07 → WP06 → WP09 → WP08
   WP10 ∥ WP11
   WP16（WP04 后） ∥ WP17（WP07 后） ∥ WP18（WP02 后，最晚 WP21 前）
        │
        ▼  门 A：单 Agent 能力与安全边界可验收（WP01–11 + WP16/17/18）
B  Work
   WP-D0 → WP-D1/D2（承载 WP12 重写）→ WP-D3 → WP-D4
                    ├→ WP13（Work API / SDK，工程部分可提前）
                    └→ WP20（Git / review / 集成，D1 后）
   WP-D5（条件触发，默认关闭）
        │
        ▼  门 B：Work v3 账本 / 回执 / 验收 / 审批冻结
C  TUI
   WP14 → WP21 v2（协议 v3）→ WP15 v2（Work 前台）
   WP19（运维 / 遥测 / 更新）∥
   WP-D6 的恢复、三源对账、迁移/备份演练（C 出口前）
        │
        ▼  门 C：协议快照/增量、Work 前台、恢复演练
D  Desktop
   WP22 v2 → WP23 v2 → WP24 v2（Work v1 只读消费端 + 工作台机制）
   WP-D6 的同机多客户端、gate-record v2、真实入口 E2E 随本阶段收口
        │
        ▼  门 D：桌面 E2E、零泄露、deferred 清单与产品化认证边界
```

## 2. 阶段 A：Agent 增强

目标：把单 Agent 的能力面与安全边界做到与 Codex / Claude Code 对等，
为 Work 提供权限、hook、信任、计划、沙箱、模型与工具底座。

| 序 | WP | 内容 | 规格 | 规模（v1 口径） | 当前状态 |
|---|---|---|---|---|---|
| A1 | WP03 | 配置诊断与热加载 | `plan/WP03-*.md` | 8 切片 / 15d / 28 AC | S1–S7a 完成；S7b–S8 待做 |
| A2 | WP05 | shell 运行时 | `plan/WP05-*.md` | 9 / 11.5d / 19 AC | S1 完成；S2–S9 待做 |
| A3 | WP04 | 权限规则统一解析 | `plan/WP04-*.md` | 7 / 11d / 28 AC | S1–S3 完成；S4–S7 待做 |
| A4 | WP07 | 项目信任门 | `plan/WP07-*.md` | 8 / 9.5d / 27 AC | S1 完成；S2–S8 待做 |
| A5 | WP06 | hooks 全链路 | `plan/WP06-*.md` | 12 / 23d / 37 AC | 未开工 |
| A6 | WP09 | 计划模式 / todo / AskUserQuestion | `plan/WP09-*.md` | 9 / 16d / 32 AC | 未开工 |
| A7 | WP08 | 沙箱 | `plan/WP08-*.md` | 9 / 16d / 30 AC | 未开工 |
| A8 | WP10 | 项目指令 | `plan/WP10-*.md` | 9 / 13d / 38 AC | 未开工 |
| A9 | WP11 | 记忆 | `plan/WP11-*.md` | 9 / 14.5d / 17 AC | 未开工 |
| A10 | WP16 | 工具、web 与媒体 | `plan/WP16-*.md` | 14 / 16.5d / 24 AC | 未开工 |
| A11 | WP17 | MCP 治理 | `plan/WP17-*.md` | 10 / 16.5d / 29 AC | 未开工 |
| A12 | WP18 | 模型与认证 | `plan/WP18-*.md` | 9 / 16d / 43 AC | 未开工 |

**顺序说明**

- 唯一必须遵守的是第 7 节的硬边。推荐先收口 WP03/05/04/07/06/09（它们构成 WP12 的硬前置），
  再并行 WP08/10/11/16/17/18。
- **未开工的 WP09/10/11 直接按 work-design 的目标形状搭骨架**（WP09 以计划图作唯一计划状态、
  todo 只是视图；WP10 指令带信任标签；WP11 只产生候选），避免先做一版 v1 再返工。
- 已完成的 WP01/02/03/04/05/07 不做回溯改造；work-design 对它们的“改造”项
  （WP04 的 deny-overrides / 授权管线基底、WP05 证据戳、WP07 TrustLabel 等）
  在 B/C 阶段作为增量落地。
- A 阶段**不实现 Work 专属语义**（账本、回执、验收门、审批中心），只保证接口不挡路。

**门 A（进入 Work 的条件）**

- WP01–WP11 完成；WP16/17/18 完成；其中 WP03/04/06/07/09 是 WP12 的硬前置，WP18 是 WP21 的硬前置。
- `cargo build -p kiana-env && cargo nextest run --workspace --profile ci` 通过
  （已知时序 flake 重试两次并确认，见 `CLAUDE.md`）。
- 主计划 M0–M2 的演示步骤与判定命令通过；`kiana doctor`、权限规则、hooks、计划模式、
  指令加载、记忆各自有可复现的验收证据。
- 明确不把 WP-D0 的领域对象提前塞进 A；A 只交付单 Agent 能力。

## 3. 阶段 B：Work

目标：把 Work 从“会话式编码 CLI + 只读侧栏”改成可证明的 Work 模式：
Work 账本、PM/Worker、派工与回执、事实图、独立验收、授权管线。

| 序 | WP | 内容 | 规格 | 规模 | 说明 |
|---|---|---|---|---|---|
| B0 | WP-D0 | 领域对象与写权限基线 | work-design P0 | 10–15d | **必须先于 WP12**；`DOMAIN-TYPES.md` + `kiana-domain`、`WORK-RECORDS-V3`、`DispatchGate`、`AcceptanceKey`、`AuthorizationPipeline` 骨架、迁移 dry-run |
| B1 | WP-D1 | 单 PM 单 Worker 闭环 | work-design P1 | 25–35d | Work v3 账本、PM 封闭决策、typed dispatch、receipt、事实图最小闭环、E2E-01..07 |
| B1 | WP-D2 | 事实图与上下文编译器 | work-design P2 | 20–30d | 失效闭包/早停/Unknown、attestation、checkpoint 失效、memory candidates-only |
| B1 | WP12 | Work 与多代理（重写） | `plan/WP12-*.md` + work-design | v1 10 / 17.5d → 并入 D1/D2 | 不再按 v1 语义单独实现；v1 的 Work API 冻结批次只作接口参考 |
| B2 | WP13 | headless 与 SDK | `plan/WP13-*.md` | 16 / 25.5d | A 后即可启动；Work API 在 D1 账本定型后收口；result 字段在 S3 前决策（R15） |
| B2 | WP20 | IDE / Git / review 集成 | `plan/WP20-*.md` | 12 / 18d | D1 后；组合集成与 worktree 隔离；Git 干净 ≠ 语义干净 |
| B2 | WP-D3 | 独立验收、集成、非编码 profile | work-design P3 | 25–35d | 隐藏测试/`SUITE_RAN`/test provenance/受保护测试、组合验收、`UserAcceptedUnverified` |
| B3 | WP-D4 | 授权管线、信任、审批、连接器 | work-design P4 | 20–25d | 以 WP04 的 rule stage 为基底，不重复规则解析；单次审批令牌、egress 默认拒绝 |
| B4 | WP-D5 | 调度、预算、并行、Sub-PM | work-design P5 | 30–40d | **条件触发，默认关闭**；只有 P1–P3 的预注册证据成立才开工，且不进任何出口门 |

**门 B（进入 TUI 的条件）**

- D0：schema / conformance 测试通过；v2→v3 迁移 dry-run 通过；同一对象双写 CI 检查为零；
  四个崩溃点测试通过。
- D1：8 条确定性不变量全过；O1 vs O0m 在 20–30 个私有任务、k=3 上有预注册方向；
  真实二进制 E2E-01..07 通过。
- D2：过期事实注入拦截率达标、无关变更误失效率达标；`C2 vs C1` 消融完成；
  attestation 不匹配零请求。
- D3：seeded defect / correct patch 的 false accept / false reject 达标；
  task / composite / diverged golden fixtures 冻结；非编码 profile 可运行。
- D4：零越权负测；跨 tenant、过期 grant、egress 绕过全拒；审批重放失败；
  连接器超时反查不双写。
- WP13 的 result golden 冻结；WP20 的 worktree 不污染主工作区。
- 只有以上成立，WP21 才可以开始写协议；否则协议会把未定的 Work 语义冻进 wire format。

## 4. 阶段 C：TUI

目标：把终端从“命令列表 + 一次性文本”升级为 Work 前台：快照/增量、ReturnView、
收件箱、审批中心、回执/证据/验收下钻；**UI 永不宣称完成**。

| 序 | WP | 内容 | 规格 | 规模 | 说明 |
|---|---|---|---|---|---|
| C1 | WP14 | 会话检查点与管理 | `plan/WP14-*.md` + work-design 改造 | 9 / 16.5d / 21 AC | WP13 后；checkpoint 按 fact/policy version 失效，与 WP12 语义统一 |
| C2 | WP21 | 控制面协议 v2（协议 v3） | `plan/v2/WP21-*.v2.md` | v2 S1–S10（v1 11 / 20d / 26 AC） | 硬前置 WP01/02/03/04/07/12/13/18；`schema_version=3`、17 个读分区、9 态审批、`decision_seq` CAS、慢订阅者溢出契约；R11 在 S8 前决策 |
| C3 | WP15 | 命令表面与 TUI 精修 v2（Work 前台） | `plan/v2/WP15-*.v2.md` | v2 S1–S6；旧 20 AC 保留为工程层 AC19–AC32 | 硬前置 WP21；四层完成语义、ReturnView、收件箱、审批中心、15 类对象矩阵 |
| C4 | WP19 | 运维、遥测与更新 | `plan/WP19-*.md` | 15 / 25.5d / 36 AC | WP03 后即可与 WP21/15 并行；`/stats` 与 `kiana stats --json` 同字节、OTel、更新回滚；R9 在 S6 前决策 |
| C5 | WP-D6（前半） | 恢复、三源对账、迁移/备份演练 | work-design P6 | 计入 D6 的 35–45d | C 出口前完成恢复顺序与演练；同机多客户端、gate-record v2、能力台账、真实入口 E2E 放到 D |

**门 C（进入 Desktop 的条件）**

- `hello` 完整协商（`protocol_schema` / `work_ledger_schema` / features / capabilities /
  `last_seq` / `ack_watermark`）；`schema_version=3` 与 legacy 投影可用。
- `foreground.snapshot` + `foreground.delta` 的 `from_seq == last_seq` 约束、
  溢出契约与 `resnapshot_required` 验证通过；事实事件不静默丢。
- 审批 9 态、`decision_seq` CAS、first-decision-wins、`E_CONFLICT{current}`、
  单次 token 全部有测试。
- WP15 v2 的 AC01–AC18 与 AC33–AC36 通过：四层状态并列展示、空态/错误态/未知、
  断线重连、焦点 lease、收件箱、审批中心、回执/证据/验收下钻、性能与渲染安全。
- `/work` 只读展示零写调用；`Unverified` 不被显示为 `Accepted` / `Passed`。
- WP19 的 `/stats`、OTel 三信号、更新 SHA256/原子替换/回滚通过。
- D6 的恢复顺序、三源对账、迁移/备份/回滚演练通过（真实二进制）。

## 5. 阶段 D：Desktop

目标：交付同机多客户端的桌面工作台，作为 Work v1 的只读消费端与交互面；
产品化认证边界收窄为“Work v1 只读消费端 + 工作台机制”，不冒充 Work v3 认证。

| 序 | WP | 内容 | 规格 | 规模 | 说明 |
|---|---|---|---|---|---|
| D1 | WP22 | 桌面 MVP v2 | `plan/v2/WP22-*.v2.md` | v2 S0–S10（v1 10 / 19d / 34 AC） | 硬前置 WP21；Tauri 2 + `kiana-host` sidecar（stdio JSONL）；五路由；`work_uid` 幂等 + GoalContract 冻结；v1 只做同机多客户端；R8/R9 在开工前决策 |
| D2 | WP23 | 桌面 v1 v2 | `plan/v2/WP23-*.v2.md` | v2 S1–S16（v1 31 / 61d / 33 AC） | `desktop/src-tauri` 独立 workspace + `--manifest-path` 门禁，tauri 永不进根 workspace；a11y/i18n 从 S1 建；检查点/文件/终端/设置/更新 |
| D3 | WP24 | Work 产品化 v2（只读消费端） | `plan/v2/WP24-*.v2.md` | v1 9 / 13.5d / 38 AC | 硬依赖 WP21/15/22/23；保留 AC01–06、AC11–38（CLI/退出码/审计/worktree/drop-ins/MDM/CI）；AC41–44/50/51 标 `deferred`；R6 在 S1、R7 在 S8 前决策 |
| D4 | WP-D6（后半） | 同机多客户端、gate-record v2、真实入口 E2E | work-design P6 | 计入 D6 的 35–45d | 与 WP23/24 一起收口；能力台账不得用历史报告充抵 |

**门 D（完成条件）**

- WP22：`kiana-desktop --smoke` 输出 `{"ok":true,"sidecar":"ready","sessions":N}`；
  审批 `args` 不出现在事件/日志/stderr/host://event/崩溃报告/快照；
  `permission_card` 畸形输入 fail-closed 且不落决定。
- WP23：六层测试与三条 E2E 路径（不可用驱动时按“协议回放 + 组件测试 + 手工清单”降级并记录）；
  根 `cargo metadata` 无 tauri；更新失败可回滚；a11y/i18n 基础契约从 S1 生效。
- WP24：AC01–06、AC11–38 通过；AC07–AC10 的真实入口场景通过；`deferred` 清单显式；
  `kiana work` 退出码、审计包两次 `cmp` 相同、worktree 无污染、MDM/drop-ins/CI 示例可用。
- 全仓最终门禁：`cargo build -p kiana-env && cargo nextest run --workspace --profile ci`；
  已知 flake 处理规则见 `CLAUDE.md`；`cargo fmt --check`、clippy、`Cargo.lock` 无变化。

## 6. 为什么是这个顺序

1. **Work 需要 Agent 底座**：没有统一的权限规则、hooks、信任门、计划状态与沙箱，
   Work 的派工、回执与验收只能建在流沙上；WP12 的硬前置正是 WP01/03/04/06/07/09。
2. **WP-D0 必须先于 WP12**：Work v3 的领域对象、写权限与迁移基线若不先冻结，
   WP12 会把旧语义写进账本，后面每个阶段都要迁移。
3. **验收必须独立于执行**：D3 的独立验收门先于 TUI/桌面的“完成”展示，
   否则 UI 只能展示模型自述或 PM 自判，正是 v2 要删除的旧形态。
4. **协议是前端的地基**：WP21 把 Work 语义冻结成 wire format；WP15/WP22 只能消费，
   不能各自造推断。v2 把依赖反转为硬链：**WP21 → WP15/WP22 → WP23 → WP24**。
5. **桌面最后**：桌面同时消费协议、TUI 对等语义、检查点、更新与审批中心；
   提前开工只会把未定的对象再实现一遍（旧 WP22/23 的 WorkGraph 就是教训）。

## 7. 依赖硬边（不可违反）

**配置与运行时**

- WP01 → WP02 → WP03。
- WP05 需 WP01/02/03；WP04 需 WP01/02/03/05。
- WP07 需 WP01；WP06 需 WP01/03/04/07；WP08 需 WP01/02/03/04。
- WP09 需 WP01/02/03/04/05；WP10 需 WP01/02/03/07；WP11 需 WP01/02/04。

**Work**

- WP12 需 WP01/03/04/06/07/09 **且需 WP-D0**。
- WP13 需 WP01/02/04/06；涉及 Work API 的切片需 D1 账本定型。
- WP14 需 WP13；WP20 需 WP01/03/05/06/08/12。
- WP21 需 WP01/02/03/04/07/12/13/18；WP14 为接口依赖。

**协议与前端**

- WP18 → WP21；WP12/13 → WP21；WP21 → WP15 / WP22；
  WP23 需 WP22/21/14/12/17/11/01/03/07；
  **WP15 + WP21 + WP22 + WP23 → WP24**（v2 反转为硬依赖）。
- WP19 与 WP15/22 是接口关系，不阻塞；但 WP22 的更新 UI 需 WP19 先收口。

**Work 设计序列**

- D0 → D1/D2 → D3 → D4；D5 只在 D1–D3 的预注册证据成立后触发，默认关闭。
- D6 的恢复、三源对账、迁移/备份演练在 C 出口前；同机多客户端、gate-record v2、
  能力台账与真实入口 E2E 随 D 收口。

## 8. 需要用户决策的点（来自主计划 7.2）

| 编号 | 内容 | 截止切片 | 当前建议 / 状态 |
|---|---|---|---|
| R15 | headless result 字段是否收窄/承诺稳定 | WP13-S3 冻结 golden 前 | 先按 AC0.3 冻结；裁剪走版本化 |
| R12 | `/init` 写 `AGENTS.md` 还是 `CLAUDE.md` | WP10-S7 前 | 建议默认 `AGENTS.md`，保留 `CLAUDE.md` 兼容候选 |
| R13 | 非交互 MCP 项目 server 批准 | WP17-S4 前 | 默认 fail-closed，是否提供显式 allow 开关需确认 |
| R10 | Linux keyring 依赖（`secret-tool`/libsecret） | WP18-S1 前 | 允许依赖则 auto 默认；否则 auto 降级 file + 一次性告警 |
| R11 | `--serve-allow-remote` 的 TLS/配对与回环限制 | WP21-S8 前 | MVP 默认拒绝非回环；远程不进入 MVP |
| R9 | 自更新与 SDK 发布策略（更新源、签名、npm 离线） | WP19-S6 / WP22-S1 前 | 先冻结“更新源 + 签名 + 回滚”三件事 |
| R8 | macOS 真机/CI、桌面签名与公证、更新签名 | WP08-S6 / WP22-S8 前 | 无真机时把 AC 标人工验收并记录证据；签名失败拒绝安装 |
| R6 | `kiana work` 退出码 2 与 auth `invalid_state` 冲突 | WP24-S1 前 | 建议保留 2 并在 `WORK-OPERATIONS.md` 明确例外，不得两套语义并存 |
| R7 | MDM 标识（发布后不可改） | WP24-S8 前 | 确认 macOS 偏好域与 Windows 注册表键（占位 `com.kiana.agent`、`HKLM\SOFTWARE\Policies\Kiana`） |
| R14 | 面板/错误文案语言 | M1 前 | 已按长期约定执行：JSON 字段/错误码英文，TUI/CLI 人读文案中文 |

到达对应切片**开工前**用 AskUserQuestion 与用户确认；未确认不得派发该切片。
R14 已有长期约定，不再单独提问；若用户改变口径，须在对应 golden 冻结前提出。

## 9. 估算与校准

- v1 口径：24 WP、709 AC、263 切片、448.5 codex 日；关键路径约 218.5 日。
- 阶段 A 的 v1 总估算（WP03–11 + WP16–18）约 178.5 日，不含已完成的 WP01/02；
  其中 WP03/04/05/07 已完成的切片应从剩余量中扣除，按切片均摊只能近似。
- Work 设计新增 D0–D6 约 165–225 日；其中 WP12 的 v1 估算 17.5 日被 D1/D2 取代，
  不重复计入。
- v2 的五份规格尚未重新拆分切片；WP15/21/22/23/24 的 v1 数字只作历史参照，
  真实工作量预计高于 v1，不在本表承诺。
- D0 完成后用 pilot 重新校准 D1/D2 与后续阶段；每次校准更新本节与相关 WP 的切片表。

## 10. 可裁剪与明确不做

- **WP-D5（调度/并行/Sub-PM）默认不做**；只有 O2 vs O1、C-flat vs 一层 Sub-PM 的
  预注册收益成立才触发，且不得为了“看起来完整”而开工。
- **WP24 的 AC41–AC44、AC50、AC51 标 `deferred`**：真实入口 E2E 的认证边界、
  桌面端对等与可用性人测需认证体系（WP-D3/D6）；未解锁不计通过。
- **Work v3 的身份/数据生命周期/产品入口**留在 D6 之后；WP24 v2 不冒充 Work v3 认证。
- 主计划 §9 的“明确不做”清单继续有效；从清单移出任何一项须先经用户决策并补 AC/切片。

## 11. 状态维护

- 每完成一个切片：更新第 2–5 节状态表与 `README.md` 的进度段。
- 每通过一个阶段门：在对应门下列出证据（commit、测试命令、报告路径）。
- 规格变更：先改 `plan/` 或 `plan/v2/`，再改本文；本文不复制 AC 细节，只保留顺序与门。
- 新增 Work 设计 WP（D 系列）：在 `design/work-design/` 下补切片书，再进 `slices/`。
