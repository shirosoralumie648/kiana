# Kiana v1 — Architecture Decisions (ADR)

> 历史快照：这些 ADR 形成于 2026-11-10。提交号、接受状态和关联文档名属于当时的移植工作树，不能作为当前版本状态。当前架构入口见[历史实现记录索引](README.md)。

> **兼容性条款处置（2026-11-11）**：本文件涉及 Pi/TS 行为保真、Session/Context 模型冻结、
> Agent Loop 接口冻结的条款，均 **Superseded by** `ADR-015-KIANA-NATIVE-PI-EXIT.md`。
> 安全、原子写、恢复顺序等工程纪律继续有效；Work 单记录模型由 `WORK-DOMAIN-MODEL.md` 取代。

> 状态：Accepted（2026-11-10，Implementation Lead）
> 适用：G0–G4。所有 ADR 均为**实施裁决**，不是对 TS 参照实现的替代描述。
> 证据标签：`S`=源码、`T`=测试、`R`=实际运行、`I`=人工检查、`U`=未验证。
> 关联：本目录的 [Evidence Matrix](EVIDENCE-MATRIX.md)。其他基线、计划和风险报告已移出当前仓库并归档。

## ADR-001 Work 权威状态与持久化底座

**决定**

1. `WorkRecord`（`kiana-session/src/subagent/work_store.rs`）是 Work 的唯一权威账本；
   `WorkGraphView` 只是只读投影，不得成为第二个状态源。
2. Work 的持久化、CAS 终态、恢复扫描继续使用现有 `WorkStore`（Durable/Memory）与
   `kiana-durable` 底座；不新增队列、不新增第二套 Durable Runtime。
3. Conversation 仍由 session JSONL 承载；Work 与 Conversation 的绑定通过
   `WorkRecord.parent_turn_id` + 父会话 `kiana.subagent.spawned` 自定义条目完成，
   不把 Work 状态写进 assistant 消息正文。
4. `kiana-session` 继续持有 Work 协议；`kiana-durable` 只做存储/事务底座。与既有
   [Work 编排记录](../../decisions/work-orchestration.md)及[Durable 记录](../../decisions/durable.md)一致。

**理由**

- 审计确认 `WorkStore` 已有 begin/finish CAS、attempts、terminal 事件与 durable 实现；
  重建会制造双写与恢复歧义（`S`：`work_store.rs`、`work.rs`）。
- 父会话条目是唯一能跨重启重建 Worker 树的现有可持久化载体（`S`：`transcript.rs`）。

**替代方案**

- 新建独立 Work 数据库：拒绝，违反 Spec“不建立第二套 WorkStore”。
- 把 Work 状态写入 assistant 消息：拒绝，会污染模型上下文与投影。

## ADR-002 会话文件原子写与单写者租约

**决定**

1. `SessionManager::rewrite_file` 改为**同目录临时文件 + 全量写入 + `flush` + `sync_all`
   + `rename` 覆盖 + 父目录 fsync**；失败时删除临时文件。临时文件名为
   `<session>.tmp.<pid>.<nanos>`，不以 `.jsonl` 结尾，会话发现逻辑忽略它。
2. 所有会话文件写入（首次全量写、append、迁移 rewrite、分支 rewrite）必须先持有
   **每文件独占 lease**：`<session_file>.lock` 上的 `flock(LOCK_EX | LOCK_NB)`。
   锁文件不删除，避免 inode 替换竞态。
3. 租约必须在**修改内存 `file_entries`/`by_id`/`leaf_id` 之前**获得；Busy 时返回
   typed `SessionBusy`，会话文件零字节写入。
4. 写前校验文件身份：记录 `(dev, ino, len)`；路径消失、inode 改变或长度改变时返回
   `SessionFileConflict`，不 append、不复活被删除文件。去掉 append 的
   `create(true)`；首次写用 `create_new`。
5. append 先检查文件末字节；缺少换行时先补 `\n`。**读取路径不再修改文件**
   （移除 `load_stored_entries_from_file` 的末尾换行补写），把该修复推迟到持锁写入时。
6. 同进程第二个 `SessionManager` 对同一路径写入也返回 Busy。这是对 TS
   `sessionLeases` 进程内共享的有意差异：Kiana 的 `Core` 只有一个
   `Mutex<SessionManager>`；fork/branch 的目标是新路径；读路径不取锁。该差异写入
   本 ADR 与测试。
7. `SessionManager` 不再 `derive(Clone)`；手写 `Clone` 复制内存状态但清空 lease 与
   文件身份，克隆体写入时必须重新取锁。

**理由**

- 审计 P0-02 与 DUR-01/DUR-02：截断式 rewrite、append 无锁、`create(true)` 复活文件。
- TS 参照实现已有 staged publish、publish lock、`#reopenIfReplaced`、`assertExpectedSize`
  （`S`：`reference_project/oh-my-pi/.../session-storage.ts`）。本 ADR 取其中
  “持锁 + 身份校验 + 原子 rename”的最小闭合集合；不做进程内共享，避免两个 manager
  同时写同一文件。

**拒绝的方案（红队纠正）**

- 在 `persist_last_entry` 里懒取锁：太晚，内存已变更。
- 只按路径加锁但不校验 dev/ino/len：无法发现外部替换/追加。
- 依赖 `create(true)` 自动重建被删除文件：会把完整会话变成“只有最后一条”的坏文件。
- 把 daemon 事件或 Work 状态写进 session JSONL 来“顺便持久化”：污染投影与恢复分类。

## ADR-003 恢复顺序、重放标记与执行所有权

**决定**

1. `AgentSession::new` 的顺序改为：构造 continuity → `begin_session`（claim）→
   `acquire_writer_lease`（或先租约后 claim，二者都在任何 canonical 修复之前）→
   `plan_manager_recovery` → 仅在 claim 成功时 `RecoveryPlan::apply`。
   Busy/拒绝路径不写任何恢复合成条目。
2. SDK 的 model/thinking 元数据 append 移到 `AgentSession` 构造成功且无
   `execution_refusal` 之后；构造失败或执行权被拒时不写元数据。
3. 恢复重放标记拆为两阶段：
   - `kiana.recovery-replay-intent`：重放前写入，表示“计划重放”；
   - `kiana.recovery-replay`：`start_run` 成功返回后写入，表示“已派发”。
   去重只认 dispatched；intent 不抑制重试。
4. `ExecutionClaim` 增加可选 `start_time`（Linux `/proc/<pid>/stat` 的 starttime）。
   存活判断为 pid + start_time 完全一致；`pid == None` 的遗留 claim 视为不可存活、
   可回收（消耗一次 attempt）。`clean_shutdown` 语义不变。
5. 子代理 resume 复用 `plan_manager_recovery` + `repair_request_view`，不把悬挂
   `tool_call` 直接喂给 provider；该行为在 W-05 落地并测试。

**理由**

- 审计 P0-03：恢复修复先于 claim，会让被拒绝的进程写坏 canonical；重放标记先写后
  dispatch 会永久抑制重放。
- pid 复用会让“活进程”误判；starttime 是现有 `cron/store.rs` 已验证的做法，
  上移到 `kiana-core::process` 供 session 复用（`S`）。

## ADR-004 上下文编译器：唯一请求路径

**决定**

1. `AgentSession::prepare_request` 是唯一权威请求组装入口。memory、recovery context、
   Work scope、hook context 都是**请求副本上的 overlay**，不修改 canonical
   `file_entries`，也不改变 `Core::projection` 的默认返回。
2. memory 召回改为 typed per-run overlay：`prepare_run` 记录本轮召回，
   `prepare_request` 的两个返回分支都注入；`MessageEnd` 只负责消费/清理，不靠
   “跳过持久化”来隐藏。
3. `standard_stream_function` 与 SDK `stream_fn` 必须经过同一个
   `apply_session_request_policy` 包装；用 `Arc::ptr_eq` 防止双重应用。
4. `transform_context` / listener 失败不得 `unwrap_or_default` 清空上下文：回退到
   未变换副本或中止本轮，并写 diagnostic。
5. Work 作用域只过滤请求副本：保留全局 compaction 摘要（记录其来源），按 turn 起点
   截断，绝不拆散 tool_call/tool_result 对。`Core::projection` 保持不变，保证无 Work
   会话字节级不变。
6. `ContextRevision` 在 `on_payload` / transport 边界写入，记录 source entry ids、
   摘要 digest 与请求摘要；同一请求不重复追加。

**理由**

- 审计 I-04/CTX-01/CTX-02：memory 在 `prepare_request` 重建时丢失；SDK stream_fn 绕过
  policy；transform 失败会清空上下文。TS 的 `transformContext` 在 provider 调用前执行
  （`S`：`reference_project/oh-my-pi/packages/agent/src/agent-loop.ts`）。
- 红队纠正：过滤 `Core::projection` 会污染所有读取方；必须只过滤请求副本。

## ADR-005 默认安全边界（分阶段）

**决定**

- **Stage 1（本阶段实施，立即生效）**：无条件安全地板，不依赖 PermissionEngine：
  1. 敏感凭据路径 denylist（`~/.ssh`、`~/.aws`、`~/.config/gh`、`.env*` 等）默认不可读，
     除非用户显式授权或目标在工作区内且被明确要求；
  2. bash/exec 默认剥离敏感环境变量（`*_TOKEN`、`*_SECRET`、`*_KEY`、`AWS_*`、
     `ANTHROPIC_*`、`OPENAI_*` 等），保留现有 `KIANA_*` 行为并扩展；
  3. `apply_patch` 走与 `write/edit` 相同的路径分类与权限决策，不再落入 `Other`；
  4. MCP `readOnlyHint` 只用于收紧（不能把未标注工具提升为 allow）；
  5. 所有拒绝写结构化 diagnostic/审计记录，不静默。
- **Stage 2（2026-11-11 实施，S0-A..F）**：`PermissionEngine` 默认 always-on；
  新增 `PermissionMode::Workspace` 作为无配置默认（显式 `mode: "off"` 是唯一关闭
  授权）。区内读/写/可静态分析执行放行；区外读/写/执行 Ask；凭据路径 Deny；
  交互式 Ask 进入审批，headless Ask→Deny。默认同时安装 `workspace-write` 沙箱
  （bash/PowerShell/`execute_bash`）。MCP stdio 的进程级默认只由产品入口
  （`kiana` / `kiana-rpc`）安装；SDK/嵌入式宿主必须自行注入 `SandboxManager` 或设置
  `KIANA_SANDBOX_POLICY`，未设置时不安装（宿主责任）。显式 `default` 保留旧语义以兼容
  既有配置；`bypass` 只能显式开启。

**Stage 1 实现记录（2026-11-10）**

- 凭据路径：`kiana-permissions::sensitive`。home 下固定拒绝 `.ssh`、`.aws`、`.azure`、
  `.gnupg`、`.kube`、`.config/gh`、`.config/gcloud`、`.config/kiana`、`.anthropic`、
  `.claude/.credentials.json`、`.docker/config.json`、`.netrc`、`.npmrc`、`.pypirc`，
  以及 `<agentDir>/auth.json`；工作区外 `.env`/`.env.*` 视为凭据。路径先 realpath
  再比较（符号链接不能绕过）。会话在 `PermissionEngine` 之前检查，**没有引擎也生效**；
  子代理 `SubagentPermissionContext::evaluate` 使用同一函数。
- 显式 `bypass` 是唯一关闭方式。**与 TS 的差异**：ClaudeCode 的 dangerous-path
  safetyCheck 在 bypass 下仍生效；Kiana Stage 1 把 `bypass` 解释为用户对全部检查的
  显式授权，避免与现有脚本/测试的 `--permission-mode bypass` 语义冲突。Stage 2
  复审时重新评估。
- `.env*` 在工作区内是正常项目文件（TS sandbox-runtime fixture 建议连工作区内写也
  拒绝；Kiana 选择不打断本地开发，Stage 2 再收紧）。
- **Stage 2 实现记录（2026-11-11）**：
  1. `PermissionMode::Workspace`（`workspace`）由 `Core::new` 在无配置且未显式
     `off` 时安装；子代理通过父策略继承；
  2. `base_decision` 的 Workspace 分支按“路径可证明在区内 + 分析可信 + 非网络 +
     非危险命令”放行执行；变量重定向、未闭合引号、已知解释器的内联脚本与危险命令
     一律 Ask。包装器（`env`/`xargs`）与未列入名单的解释器仍有静态漏报，属残余
     风险（THREAT-MODEL）；沙箱只限制写与网络，不提供读隔离；
  3. `ReadOnly` 的读边界收紧为工作区内，区外 Deny；
  4. 修复 `kiana_permission_paths` 注入键可替换真实 `path` 的绕过（改为并集 +
     会话层无条件删除客户端自报键）；
  5. `execute_bash` / RPC user_bash 与工具路径共用 `scrubbed_shell_env`；
  6. 子代理不能从非 Workspace 父会话获得 Workspace；Workspace 父只允许 `ReadOnly`
     收窄。用户 Reject 写 JSONL 审计；读动作不再豁免 `/dev/null` 等中性路径；
  7. 测试：`kiana-permissions/tests/security_baseline.rs`、
     `kiana-session/tests/security_baseline.rs`、`kiana-tools/tests/env_scrub.rs`、
     `kiana-extensions` 权限钩子单测。G0 判定仍以绑定 commit 的 Gate 记录为准。
- 环境剥离：bash/powershell 共用 `resolve_spawn_context` → `scrubbed_shell_env`。
  剥离 `*_KEY`/`*_TOKEN`/`*_SECRET`/`*_PASSWORD`/`*_CREDENTIAL` 与
  `DATABASE_URL`/`REDIS_URL`/`MONGODB_URI`/`DOCKER_AUTH_CONFIG`；保留 `PATH`/`HOME`/
  `SHELL`、`SSH_AUTH_SOCK` 与 `KUBECONFIG`（代理/指针不是秘密）。hook 仍可在之后
  增删变量（受信任宿主代码）。
- `apply_patch`：`classify_with` 归为 `Write`；会话用 `kiana_tools::streaming_parser`
  解析 Add/Delete/Update/Move 目标并写入 `kiana_permission_paths`，权限层据此执行
  PathPrefix/受保护目录/持久批准规则。解析失败不注入路径 → 只能“允许一次”，不会
  退化成工具级 Allow。
- MCP `readOnlyHint` 不再放行（read-only 模式仍拒绝）；`destructiveHint`/
  `openWorldHint` 继续只收紧。
- 审计：拒绝写 `<session>.audit.jsonl`（`kiana-json` 编码、`flock` 串行、append +
  `sync_data`），字段 `timestampMs/sessionId/toolName/action/decision/source/reason/
  target/argsSummary`，只含已脱敏摘要；写失败仅 stderr 诊断，不改变决策。子代理的
  地板拒绝目前只进入子代理转录，不单独落审计文件（Stage 2 补齐）。

**理由**

- SEC-01 与 P0-01 要求“默认不可静默暴露凭据/主机环境”；Stage 1 在不动整个权限模式
  的前提下关闭最高危洞。Stage 2 与 ClaudeCode 默认 always-check 对齐，但影响面大，
  不能与数据面修复混在一个不可回滚的提交里。
- Worker 权限永远不超过父会话授权；子代理不继承 `task` 工具（ADR-007）。

## ADR-006 Worker 身份与恢复

**决定**

1. `WorkRequest` 增加 `profile_hash`（行为字段的 canonical JSON SHA-256）与可选
   `profile_revision`；`build_work_request` 计算并写入。
2. `WorkRecord.parent_turn_id` 在新 Work 创建时写入 `<runSequence>:<turnIndex>`；
   resume 优先使用当前 turn，回退原值。
3. 父会话在 Work 成功 prepare 后写 `kiana.subagent.spawned`（SubagentLink），
   使 Worker 树可从会话文件重建。
4. resume 在读取原记录后、任何 ledger 写之前比较 `profile_hash`；不一致返回
   `ProfileDrift`，不把原 Work 标成 interrupted。旧记录 `None` 允许并写 diagnostic。

**理由**：审计 W-01/W-05 的 name-only 身份与 resume 漂移；红队确认必须用有效定义
（effective definition）而非名字。`sha256_hex`/`kiana_json` 已在仓库内（`S`）。

## ADR-007 委派入口：模型可见 `task` 工具

**决定**

1. 产品入口选择模型可见工具，wire name 为 `task`（与 oh-my-pi 一致；ClaudeCode 的
   `Agent`/legacy `Task` 仅作 schema 参考）。
2. M0 schema 为 `{description: string, prompt: string, subagent_type?: string,
   run_in_background?: boolean}`；`run_in_background` 在 W-03 前只接受 false 或返回
   明确错误。
3. 工具定义为 session-level builtin，`default_active = false`；通过
   `--tools +task` / `defaultTools` 显式启用，不改变 8 个内建工具的默认集合。
4. 工具执行通过 `run_on_session_thread` 调用现有 `spawn_named_subagent_with_work`，
   不新建运行时；子代理可调用工具中排除 `task`，防止递归重入父会话。
5. M0 不新增 CLI delegate 子命令；CLI/RPC 入口沿用现有 `prompt`，Work 由模型工具创建。

**W-01 实现记录（2026-11-10）**

- `subagent/task_tool.rs`：`task` 为 session-level 内建定义，`default_active = false`；
  `description/prompt/subagent_type/run_in_background` schema 与 ADR 一致。
- 执行桥：`TaskDelegator` trait + `SessionTaskDelegator`（持有 `Weak<Core>`，避免
  Core↔AgentSession 循环），经 `run_on_session_thread` 投到常驻 `LocalSet`；工具 future
  只 await `oneshot`。
- 委派：`spawn_named_subagent_with_work`；有 `durable_work_store()` 时注入 Work 账本，
  没有时保留 Work 身份并在结果 `persisted=false` 标注（W-05 再收紧）。
- 身份：`WorkRecord.parentTurnId = <runSequence>:<turnIndex>`（所有 Work，不只 task）；
  `WorkRequest.profileHash` 为行为字段哈希；`resume_work` 在任何账本写入前比较 hash，
  漂移返回错误且不关闭原记录。
- 父会话：运行后追加 `kiana.subagent.spawned`（`SubagentRunOutcome.link`），Worker 树可
  从会话文件重建。
- 递归：`subagent_parent_context` 过滤 `task`。
- `run_in_background=true` 返回明确错误，不静默前台执行（W-03 接管）。
- SDK：`sdk_exports` 导出 `TaskRequest/TaskOutcome/TaskDelegator` 与 Work 账本类型。
- M0 偏差：`description` 只进入工具结果 details，Work 账本没有独立描述字段；产品级
  真实模型 E2E 仍待 G4（当前证据为 faux provider 的会话级全链路）。

**理由**：审计 W-01 确认产品路径只缺委派工具；TS 有 `task`/`Agent` 先例。
默认关闭满足“opt-in、默认路径不变”的既有 ADR。

## ADR-008 有界后台 Worker 生命周期

**决定**

1. `BackgroundTaskManager` 增加**进程级** `Semaphore` 与持久化 `Queued` 状态；
   默认 `max_concurrent = 4`、`max_queued = 64`，可配置。per-session 限制不够，
   因为多个会话共享同一进程。
2. `Queued` 不是终态；sweep 将其视为 `process_lost_before_start`，不尝试恢复闭包。
3. Work-backed attempt 的终态由 Work 账本 + resumer 决定；sweep 不再无条件跳过，
   而是调用 resumer：有确定 Work 终态则关闭 task，无则保持 Running 等 `recover_work`。
4. 普通 bash 后台任务崩溃后保持 `Interrupted(process_lost)`，**绝不重放**，因为没有
   持久化的命令/退出证据，重放会重复副作用。
5. 跨会话 Work sweep 只有在显式开启跨会话恢复时执行；默认限定当前会话，并在诊断中
   说明未覆盖范围。

**理由**：审计 W-03/W-05；红队确认 per-session semaphore 不是全局上限、普通 bash
不可重放。

## ADR-009 验证门禁

**决定**

1. 验收 receipt 是主证据；review findings 是辅助证据，不能替代 receipt。
2. `RequirePassed` 收紧为：`Failed` **和** `Unverified` 都使 Work 失败；新增显式
   `AllowUnverified` 供兼容旧宿主。**（历史修订记录，见 [SPEC-V1.1-DELTA](SPEC-V1.1-DELTA.md) D5 与
   `APPROVAL-AND-VERIFICATION.md`）** 产品委派路径默认 `RequirePassed` 且 criteria
   必填；`ReportOnly` 仅保留给旧 SDK/legacy 适配器。
3. staged verify 阶段：`severity == "error"` 的 finding 使 Work 失败；warning 记录并
   要求确认；info 只记录。reviewer 必须是只读内建定义，或由调用方显式指定 owner；
   不能默认落回全工具声明者。
4. `verify_work` 只在能读取持久化证据时提供；仅有 hash 不足以复核 raw output。
   在 W-04 先补 `WorkEvidence` 的 tool_call_id/原始参数/输出摘要引用，再暴露 API。
5. `AcceptanceReport` 增加 resolved workdir（serde default），使验收根可审计。

**理由**：审计 W-04/VER-01；红队指出 hash-only 无法复核、review severity 可注入，
因此 receipt 优先、review 只做门禁补充。

**实现记录（2026-11-10，W-04）**

1. `WorkAcceptancePolicy::RequirePassed` 拒绝 `Failed` 与 `Unverified`；新增
   `AllowUnverified`（仅拒绝 `Failed`）。两者都要求非空 criteria。为保证旧宿主
   文案兼容，`AllowUnverified` 的校验错误仍沿用 `require_passed needs at least one
   acceptance criterion`（wire 文本不变）。
2. review 门禁：`stages::ReviewGateSummary` 跨 stage 累积 error/warning/info；
   `error` 只在终态本来为 `Completed` 时改写成 `Failed`（错误文本
   `review findings blocked the work: N error finding(s): ...`，最多列 3 条），
   `Cancelled`/`TimedOut`/`Failed` 保持更高优先级。warning 不阻断，`WorkResult.reviewGate`
   写 `warnings` 与 `requiresConfirmation: true`；info 只累加 `infoCount`。
   `SubagentRunOutcome.review_gate` 与 `WorkResult.reviewGate` 都带 serde default，
   旧账本可读回。
3. 未显式声明 `owner` 且产出 `review_findings` 的 stage 缺省使用内建只读
   `reviewer`（`read`/`ls`/`grep`/`find`，`permissionMode=read-only`，
   `omitClaudeMd`）。显式 owner（包括声明者自己）仍被尊重；成员测试
   `the_default_reviewer_cannot_modify_the_workspace` 证明 `write` 调用在缺省
   reviewer 下只得到 “Tool write not found”。
4. `WorkEvidence` 新增 `toolCallId`、`arguments`、`output`（每项序列化后 ≤ 8 KiB
   才保留原始值，超过只留 sha256；旧记录反序列化为 `None`）。`verify_work` 逐条
   重算 sha256：原始值缺失 → `Unverifiable`，不一致 → `Mismatch`，只有“至少一条
   证据且全部 Verified”才 `verified=true`。复核不声称能恢复超过上限的输出。
5. `AcceptanceReport.workdir` 记录 `canonicalize` 后的验收根（失败时保留原声明
   路径）；旧记录反序列化为空字符串。

**未覆盖/UNVERIFIED**：真实模型产品入口 E2E 尚未运行（仅 faux provider）；warning
的“要求确认”目前是结构化数据（`requiresConfirmation`），交互式确认 UI 留待
W-06；`verify_work` 不重新读取子会话 JSONL（ledger 内有界原始副本是复核依据）。

## ADR-010 工程运营与证据

**决定**

1. 只保留一条重型 Cargo/Nextest 流水线；`CARGO_BUILD_JOBS=4`，nextest
   `--test-threads 4`（CI profile 的 8 仅在明确扩容后使用）。
2. 先 `cargo check -p`，再单 crate nextest；全量 gate 前确认磁盘，禁止
   `cargo clean`/删除 `target`。
3. 每个 Gate 变化必须同时更新 `EVIDENCE-MATRIX.md` 与 `TEST-LEDGER.md`，记录命令、
   退出码、时间、证据路径；没有运行证据的能力标 `UNVERIFIED`。
4. 不新增依赖；确需新增时同步 `ARCHITECTURE.md` 附录 A 并给出 TS 溯源。
5. ~~行为保真优先；有意偏离 TS 的安全修复必须在本文件记录理由与测试。~~ **Superseded by ADR-015**：安全修复仍须记录理由与测试，但行为保真不再是强制约束。
6. 实现者不得自宣通过；核心改动由不同上下文的 reviewer 审查，Build Coordinator
   执行并记录测试。

## ADR-011 Work 作用域上下文与 ContextRevision（W-02）

**决定**

1. active Work 的选择是**显式**的：`AgentSession::set_active_work(Option<WorkId>)`
   追加一条 `kiana.work.focus` custom entry（data `{"workId":"<十进制>"|null}`）。
   custom entry 不进入 LLM 上下文，只作为历史归属分界；选择随会话文件持久化，
   重启后 `active_work()` 仍可读回。**（V1.1 Superseded，见 `WORK-DOMAIN-MODEL.md` §7）**
   v2 focus 保存 `workUid` + `ownerConversationId`；旧数字 id 仅在能按当前会话账本
   解析时重绑，否则 `detached=true` 且不进入请求。
2. 请求投影按标记划段：第一条标记之前是公共基线，始终保留；两个标记之间的消息
   属于对应 Work；当前 Work 的片段与 system/compaction 条目保留，其它 Work 的片段
   **只从请求副本移除**。持久化 JSONL 不删改（CTX-02 的时间线不变）。
3. **（V1.1 Superseded，见 `CONTEXT-INVARIANTS.md` §3）** 投影里找不到 focus 标记
   （被压缩裁剪/旧会话/owner 不匹配）时不得退化为完整投影：Work-enabled 会话返回
   typed `ContextScopeUnavailable`（`Degraded`），仅当调用方显式
   `allow_degraded_scope` 才允许完整投影并记录 `degradedReason`。
4. active Work 且账本可读时，向请求副本追加有界的 `<work-context>` system 消息
   （objective、acceptance、acceptanceStatus、terminalError、evidenceCount，均做
   XML 转义与字符上限）。账本不可读时静默降级并写 continuity 诊断。
5. `ContextRevision` 在 `prepare_request` 完成全部请求副本注入（hook/recovery/
   memory/work context）后计算：来源条目 id、排除条目数、token 估算，
   `final_request_digest = sha256(kiana-json({"messages","tools"}))`。该摘要与测试
   捕获的实际请求副本一致；不保存请求正文，不写会话文件。
6. **（V1.1 Superseded，见 `CONTEXT-INVARIANTS.md` §3）** 仅 `LegacyChat`（从未启用
   Work）的投影与旧行为逐字节一致；已有 Work 但无焦点必须返回 `WorkFocusRequired`，
   不得回退全量历史。

**已知边界（V1.1 Superseded，见 `CONTEXT-INVARIANTS.md` §5）**：全局压缩摘要会跨
Work 污染；V1.1 要求活动 Work 写 `kiana.work.context_checkpoint` 并按 Work 作用域
重建，禁止把其它 Work 内容带入当前 Work。`transformContext` 中晚于 `prepare_request` 的
改写（强制 system prompt 等）不在 digest 内——当前产品路径下这些改写只影响
system 消息，测试以恒等 transform 验证 digest 与实际副本一致。

**理由**：CTX-02 要求显式选择、A 专属事实可回取、B 专属内容不进入 A 请求、
完整时间线不变；不做语义分类器，先实现确定性策略。

## ADR-012 `/work` 产品命令（W-06 最小切片）

**决定**

1. `/work` 加入 `panel_commands::PANEL_COMMANDS`（不进入冻结的 24 个内置命令表），
   支持 `list` / `use <id>` / `clear` / 无参数状态。headless 文本同时服务 print 模式
   与 TUI（`execute_headless` 单一实现）。
2. `use <id>` 必须能在本会话 durable 账本里读到该 Work；没有账本或 id 不存在时
   返回明确错误，不静默切换一个不存在的上下文。
3. TUI 在面板分派阶段异步执行 `/work`，输出逐行写入聊天区（`show_panel_text`，
   muted 色、保留滚动历史），用法错误走 `show_warning`。`/work` 不打开新面板，
   `PanelCommandInfo.tui=false`。
4. print 产品入口新增 CLI 冒烟：`kiana --print "/work list"` 输出
   `Work ledger is not enabled for this session.` 且退出码 0；`/work bogus` 在
   stderr 输出用法并退出码 1。命令拦截发生在模型请求之前（测试锁定零 provider 请求）。
5. RPC 协议暂未新增 `/work` 方法；RPC 客户端仍只看到内置命令表。跨会话 sweep 与
   可视化 Work 面板留待后续。

**理由**：最终验收要求“从真实产品入口切换任务”。print/TUI 的 `/work` 复用 W-02
的 `set_active_work`，且可在无模型凭据时验证；RPC 方法面需要协议扩展，单独推进。

## ADR-013 有界后台 Worker（W-03）

**决定**

1. `BackgroundTaskManager::start` / `start_local` 共享**进程级** `tokio::Semaphore`
   （`BACKGROUND_PERMITS`），默认上限 8，可用 `KIANA_BACKGROUND_CONCURRENCY` 或
   `configure_background_concurrency`（首次使用前）覆盖。per-session 上限不作为全局
   语义（延续 R-09）。
2. 立即拿到许可的任务记录为 `Running`；拿不到的记录为新增状态 `Queued`，并在
   Semaphore 的 FIFO 等待队列里等待。许可释放后由等待任务自己把 journal 记录推进
   `Queued → Running`（`mark_running`），不依赖别的线程抢 CAS。
3. `Queued` 是非终态但不是运行中：`is_terminal=false`；进程崩溃后由 sweep 按
   `Interrupted` 终态化一次（通用任务没有可重放的闭包）。Work-backed 的 Queued
   记录仍按既有策略留给所属会话的 `recover_work` 对账。
4. `BackgroundTaskNotification` 增加 `workId` / `runId`（serde default），workBacked
   终态通知可以让父会话直接定位 Work 账本证据；`acceptance`/`usage` 继续随通知下发。
5. `task` 工具的 `run_in_background=true` 打开：走
   `spawn_named_subagent_with_work_in_background`，立即返回 taskId/workId/runId/
   outputPath；没有 `continuity.background` 或 durable Work 账本时返回明确错误，绝不
   静默改前台。

**已知边界**：后台 Queued 记录不跨进程重放（闭包不可序列化）；重启后它会被
sweep 终态化为 `Interrupted`，需要继续的工作应通过 Work 账本显式 `resume_work`
（W-05）。后台 task 工具暂不在父会话写 `kiana.subagent.spawned`（子会话 id 在启动
后才可知），Work 账本与完成通知承担身份关联。

## ADR-014 Work/checkpoint 恢复（W-05 最小切片）

**决定**

1. 子代理 resume 时在 **agent 初始状态**修复 tool_call/tool_result 配对
   （`runner::repaired_initial_messages`）：为每个悬挂 toolCall 补一条
   `is_error=true` 的合成结果（文本明确“没有记录结果，先检查工作区”），丢弃找不到
   调用的孤儿结果，并按 toolCall 顺序重排结果。修复不写 transcript；下次恢复会再次
   确定性生成，provider 不再看到非法的 `tool_use` 无 `tool_result` 历史。
2. `/restore` 加入 panel commands：无参数只预览最新 checkpoint（commit、快照数、
   最后触达时间）并要求 `/restore confirm`；只有显式 `confirm` 才调用
   `restore_checkpoint`。错误参数在任何 I/O 之前返回用法；TUI/print 共用
   `execute_headless`。
3. checkpoint 的每 turn/目录去重标记只在 `take` **成功**后写入。git/IO 失败不再把
   `(turn, workdir)` 永久标记为已检查，同一 turn 的后续 mutating tool 会重试；
   避免一次瞬时故障让工作区失去恢复点。
4. profile 行为漂移在改动账本之前拒绝（W-01 已实现并保留）；restore 继续只还原
   “agent 最后写入”的文件，用户手改进入 `skipped_user_edits` 并在命令行输出。

**已知边界**：`/restore confirm` 是显式文本确认，不是交互式二次弹窗；`--resume`
仍指会话恢复，Work 恢复走 SDK `resume_work`；后台 Queued 记录重启后按
`Interrupted` 终态化，自动重放不在本期范围。真实模型 kill/resume E2E 无凭据，
标 UNVERIFIED。

## 红队纠正登记（必须持续遵守）

| # | 被否定的方案 | 采用方案 |
|---|---|---|
| R-01 | 在 `persist_last_entry` 内懒取 lease | `append_entry` 修改内存前取 lease |
| R-02 | 仅 per-path lease，无身份校验 | lease + dev/ino/len；冲突 fail-closed |
| R-03 | 依赖 `create(true)` 重建文件 | 去掉 `create(true)`；缺失即 conflict |
| R-04 | `rewrite` 后继续用旧 append fd | 每次 append 重新 open；rename 后新 inode |
| R-05 | 声称 SIGKILL 后无 temp 残留 | 测试只断言下次打开忽略/回收 temp |
| R-06 | 用 `JsonRecordStore`（serde_json）持久化 daemon 事件 | 走 kiana-json 编码后再持久化 |
| R-07 | 过滤 `Core::projection` 实现 Work 上下文 | 只过滤 `prepare_request` 请求副本 |
| R-08 | memory 只删注入点/跳过 MessageEnd | typed per-run overlay + 显式消费 |
| R-09 | per-session 并发上限当全局 | 进程级 Semaphore |
| R-10 | `verify_work` 仅凭 hash 复核 | 持久化原始 evidence 引用后再提供 |
| R-11 | 跨会话 sweep 默认全量 | 默认当前会话，跨会话需显式开关 |
| R-12 | `task` 工具默认创建 durable Work | 显式注入 durable store + session_dir + acceptance；continuity 关闭时清晰失败 |
