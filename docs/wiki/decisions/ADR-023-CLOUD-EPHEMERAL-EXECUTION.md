# ADR-023：云端临时执行环境（提议设计稿，默认关闭）

状态：提议（仅设计稿，默认关闭，未批准实装、未实装）。关联 issue：#187、#552；最后核对 2026-12-26。

编号说明：本目录当前最大编号为 ADR-022，本稿按编号连续取 ADR-023。open issue #447 也曾提议使用 ADR-023 编号；#447 后续若产出 ADR，应取当时目录最大编号加一，不得覆盖或重号。

> 阅读前提：本文只是设计稿，不改变任何当前行为，不修改 [ADR-020](ADR-020-ACCOUNT-PM.md) 正文或[长期决定](standing.md)，也不开通任何付费 Cloudflare 套餐。在用户拍板待拍板项并另立实装任务之前，ADR-020 与现有实现原样有效。

## 一、背景、范围、术语与默认关闭边界

### 1.1 痛点、前置门禁与不在范围

执行设备（用户自己的电脑）离线时无法接单。云端临时执行环境的目标，是让没有电脑在线的用户也能把**有明确可判定验收条件、限时、限资源**的任务交给平台创建的一次性隔离环境执行，并把结果以分支或 Draft PR 交回。

#187 负责人于 2026-12-25T13:38:30Z 拍板：本次只批准写一份默认关闭的新 ADR 设计稿，**暂不批准付费 Cloudflare Containers 预算、不实装容器、不修改 ADR-020 正文**。本稿合入后 **#187 保持 open**（本任务只关闭 #552）。未来启动实装的前置门禁缺一不可：**#185（云端主 PM 多步推理）完成、#455（真实账号链路验证）完成、本 ADR 获用户批准、实测容器成本后预算经用户确认**，之后另立实装 issue。#455 在 2026-12-25 的评论中只批准用 `free` 免费套餐验证已有链路，而 Cloudflare Containers 本身要求 Workers Paid 付费套餐——“先测成本”与“免费套餐不能开容器”的矛盾列入拍板项 2 的小额 spike 预算选项。

明确**不在范围**（#187 与 #552）：长期运行的云端开发机；图形桌面和浏览器操作。本次文档任务也不修改 `standing.md`、不修改 `docs/wiki/decisions/ADR-020-ACCOUNT-PM.md`、不修改 `cloud/wrangler.toml`、不改 `cloud/README.md`、不改任何 `.rs`/`.ts`/`.py` 代码、不改版本号与 `CHANGELOG.md`、不开通任何付费套餐、不写任何容器实装代码。

### 1.2 术语与正交维度

按 #174 的统一口径：`组织` 是付款和管理成员的主体（个人用户是单成员组织）；`空间` 是组织下隔离密钥、预算和模型的单元；`团队` 只指 AI 角色，不指真人组织；`项目` 只指设备上登记的代码目录（计费主体称“组织/账号”，云端仓库映射称“项目别名 → 授权 GitHub 仓库”）。`pm.location`（PM 账本放在本机、云端 Account DO 还是自托管地址）与“工单执行位置（在我的电脑上 vs 在云端临时环境）”是**两个正交维度**，账本在云端不等于代码在云端执行。

### 1.3 与 ADR-020 的张力：逐字引用原文

#552/#187 背景里“项目文件留在执行设备，不进入普通回执”是对 ADR-020 第 5 行与第 20 行的**概括**，不是逐字原文；尤其 `:20` 原文用词是“**不应**”而非“不得”或“绝不”。以下逐字引用 `docs/wiki/decisions/ADR-020-ACCOUNT-PM.md` 原句：

- `:5`（场景）：“项目、模型凭据和审批策略留在各自的执行设备。”
- `:11`（决定 3）：“先持久化工单，再转交已登记的执行设备。设备在本机项目组合中预留任务，通过现有 `work take` 执行。最终验收依据设备上的独立检查。账号 PM 核对绑定关系、Run、检查条数和每项结果。没有充分证据的结果留给用户复核。”
- `:20`（取舍末条）：“账号服务处理明文任务和必要的审批摘要。项目文件、工具执行日志与颁发给其他服务的密钥不应进入普通回执。需要保密的委托可留在受控设备本机。”
- 另参 `:12`（决定 4）：“模型提案默认需逐张确认，只有用户主动开启的只读自动派工例外。”以及 `:10`（决定 2）：“它不持有项目路径、设备凭据、进程、扩展、MCP 或文件工具。”（指 `kiana-pm-core` 核心不持有进程/凭据/文件工具；本设计把执行进程放在独立适配层与容器 agent，核心状态机仍只产意图。）

云端临时执行环境若允许平台侧拉取仓库代码进一次性容器，就触及 `:5` 的“留在各自的执行设备”与 `:11` 的“转交已登记的执行设备、`work take`、设备上的独立检查”。因此本稿不偷改 ADR-020，而是把“是否做有界例外修订、具体改哪句”列为拍板项 1；未拍板前 ADR-020 一字不改、功能保持关闭。

### 1.4 默认关闭时的事实链：即使 `pm.location = cloud` 云端也看不到项目文件

今天的事实链由代码保证：

- `crates/kiana-pm-core/src/routing.rs`（`:1-3` 模块原则与 `select_with_history` `:100-139`）只在传入的 `devices` 列表里按项目归属、在线状态、`permits` 权限组合选机；候选为空或不唯一时返回 `no_eligible_device`/`device_unavailable`/`choose_device` 或保留 `queued`/`attention`，**不静默换机**。
- 云端 Account DO 的 `pm_devices`（`cloud/src/service/relay/pm.rs:341`）只从 D1 已登记设备表与在线 WebSocket 读出真实登记设备，从不包含云端临时环境。
- 执行端 `crates/kiana-coding-agent/src/executor/tickets.rs:2` 明确写着 `No workspace path, environment variable or command comes from the relay.`——工作目录路径来自本机项目组合登记，不来自中继或模型文本。

所以**默认关闭时，即使 `pm.location = cloud`（账本在云端 Account DO），项目文件、模型凭据、审批策略仍留在登记设备上，普通回执不含项目文件**。同时如实说明现状边界：按 `docs/wiki/17-account-pm.md`（`:31`、`:55`），普通派工目标、验收条件与审批摘要本身对账号服务是明文可见的（“普通派工及审批摘要对账号服务可见”），本设计不夸大“账号服务完全看不到任何文本”，只保证项目文件本体、工具日志正文和密钥不进普通回执。

### 1.5 三层默认关闭开关（缺一不可）

1. **平台/部署管理员总开关**：默认 `false`。关闭时预检与建云单 API 立即拒绝（目标 10 秒内生效，返回 `cloud_disabled`）；进行中的工单按管理员预设安全策略收尾（安全点 drain 后销毁或立即 drain 销毁，紧急安全事件直接吊销凭据销毁）。任何关闭都**绝不把在跑或排队的云单自动改派到本机**。
2. **组织/账号功能开关**：默认 `false`。未开启时云端预检和建单返回 `cloud_disabled`，不创建任何容器、不接触任何仓库代码，也不做 GitHub 仓库预检拉取。
3. **单张工单显式选择“在云端临时环境运行”并确认**：每次派工默认单选都是【在我的电脑上】，用户必须在确认卡主动点选云端、核对报价与规格后带 `confirmed: true` 二次确认（走云端专用确认端点，不复用可绕过确认的通用 `Choose`）。

### 1.6 绝不自动切换与整单不可变

- 本机设备离线、全部设备离线、本机繁忙、`history_choice` 历史偏好、模型提案/规划器建议、`autoRead` 只读自动派工，**全部不能自动选中或触发云端执行**。`autoRead` 只限本机只读自动派工；模型提案即便在文本里建议云端，也只能生成一张草稿，仍须用户在确认卡显式选择云端并确认（符合 ADR-020 `:12`）。
- **云端目标永不进入 `pm_devices()` 和 `Desk::snapshot().devices`**。代码铁证在 `crates/kiana-pm-core/src/routing.rs:126-134`：当 `eligible.len() == 1` 时 `select_with_history` 在 `:126-128` 直接 `Ok(eligible.remove(0))` 自动选中唯一候选；同项目多候选时 `:129-134` 的 `history_choice` 会按历史选择自动挑设备。一旦把云端混进设备列表，本机全离线只剩“云端”这一个候选时，普通工单就会被自动派上云端，直接违反 ADR-020。因此 `CLOUD_TARGET_ID` 只是 `Ticket.device` 上的特殊字符串标记，从不进入候选设备集，`routing::select` 永远不会选中它。
- **选定执行位置后整单不可变**：运行中的云工单不会因为本机突然上线而切回本机，也不会因为云端故障静默切到另一台本机设备；用户想换执行位置，只能显式取消当前运行后重新发起一次新派工（新 `task_id`）。

## 二、把云端当作特殊执行目标接入派工、审批与独立验收（数据流与控制流）

### 2.1 复用什么、不复用什么；序列化铁律

**复用**的是 `kiana-pm-core` 的 `Desk` 工单状态机、`State` 六态（`Queued`、`Running`、`Accepted`、`NeedsReview`、`Cancelled`、`Failed`）、`WorkMessage` 审批消息协议（`ApprovalRequest`/`ApprovalDecision`/`ApprovalClosed`）、`Action::Decide` 审批决策入口与 `delivery.rs` 独立验收裁判。**不复用**本机 `routing` 自动选机、本机项目组合目录预留与 `work take`、设备 WebSocket 中继（`self.socket`/`send_job` 设备通道）和 `WorkDispatch` 的本机路径语义。

`Desk`、`Ticket`、`Request`、`Action`、`Preferences`、`WorkDispatch`、`WorkResult` 均带 `#[serde(..., deny_unknown_fields)]`（`crates/kiana-pm-core/src/lib.rs:102,111-115,177,187,196,227,240` 与 `crates/kiana-protocol/src/mesh_sync/relay/work.rs`）；`State`（`lib.rs:39-46`）是 `snake_case` 封闭枚举，**没有 `#[serde(other)]`**。因此未来实装的硬约束是：**不给上述任何类型加 serde 字段，不给 `State` 加 `Paused` 或 `Cloud*` 变体，不挪用 `MeshTaskDispatch.ephemeral`**（PM 在 `conversation.rs:143` 写死 `ephemeral: false`，消费方未全部审计）。云专属状态全部放独立 D1 表 `cloud_runs`（phase 到 Ticket 六态的映射见 2.7）。

### 2.2 关键标识与 `cloud_runs` 权威状态

- 常量 `CLOUD_TARGET_ID = "cloud-ephemeral"`。`Ticket.device` 类型是 `Option<String>`（`text_ok` ≤256 字节），不要求 UUID，因此 `"cloud-ephemeral"` 合法；它不是 D1 `devices` 表里的 UUID，也不会与 `domain::valid_id`（`cloud/src/service/domain.rs:48`）校验的设备 UUID 冲突。它永远不出现在 `pm_devices()` 或 `snapshot.devices` 里。
- `cloud_runs` 是云端运行的权威状态表，主键 `run_id`（本 attempt 的 `cloud_run_id`，UUID），字段含 `task_id`（UNIQUE）、`root_dispatch_id`、`attempt`、`phase`、`dispatch_state`、`billing_stopped_at`、计费时间片累计 `accumulated_billable_ms`、免费时长与单价快照、`price_version`、`hard_deadline_at`、`destroyed_at`、`destroy_evidence` 等（完整字段见第十二章迁移规划）。
- `cloud_runs` 内部 `phase` 到 `Ticket` 封闭六态的映射（`State` 不变）：
  - `preflight_done`（确认前）→ 不建 `Ticket`；
  - `queued` / `queued_capacity` / `starting` → `State::Queued`；
  - `running` / `waiting_approval` / `waiting_user` / `paused_budget` → `State::Running`（审批卡由 `WorkMessage` 放入 `ticket.approvals`）；
  - 验收通过交付完成 → `State::Accepted`（必须经 `delivery.rs` 判定 `verified`）；
  - 验收证据不足 / 超时 `Desk::expire` / 部分失败待人工复核 → `State::NeedsReview`（`attention` 用 `"needs_review"`、`"expired"` 或 `"cloud_run"` 等既有字符串语义）；
  - 用户主动取消 → `State::Cancelled`；
  - 不可恢复执行失败 → `State::Failed`。
- 终态交付详情、分支、PR、费用区间、销毁证据一律以 `cloud_runs` 和云端详情接口为准，**不依赖 `Desk` 在超时或取消后仍然接收帧**。

### 2.3 预检与确认阶段为什么不写 `Desk.tickets`

预检与待确认阶段**只写独立的 D1 预检表 `cloud_run_preflights`**（带 `expires_at = now + 10 分钟` 的建议 TTL，数值可配），**绝不调用 `core::apply_advised`、不预先往 `Desk.tickets` 写工单**。原因全部来自真实代码：

1. `Action::Message` 预建单会经过 `command_message`（`crates/kiana-pm-core/src/conversation.rs:314-361`）：先查 `quick_reply`（命中问候/进度类短语直接返回 `Ok(Vec::new())` 建 0 张单，而 `store.rs:108` 已把该 request id 记入 `seen` 去重）；按 `Draft::steps` 把 2–4 行以 `@` 开头的文本拆成多张单；`draft.route` 在传入真实 `devices` 时可能经 `select_with_history` 直接把工单派到本机设备并产出 `TaskDispatch` Outbound（`conversation.rs:451-477`）。反过来传空 `devices` 又会得到 `attention = "no_eligible_device"` 而非 `"choose_device"`。
2. 预建 `Queued(device=None)` 工单让用户点现有 `Choose` 确认也不安全：`Desk::snapshot`（`lib.rs:275-277`）会给所有 `Queued && device.is_none()` 工单附上真实本机 `choices`；`Action::Choose` 在 `t.plan.is_none()` 时**不要求 `confirmed`**（`conversation.rs:249-251`），`choose`（`:363-392`）不检查 `confirmed` 就把工单派到所选本机设备——旧客户端或脚本可用 `Choose{confirmed:false}` 把“待云确认”单劫持派到本机。同时 `new_ticket` 限制 `state.active()` ≥12 报 `Error::Full`（`conversation.rs:420`），用户放弃确认会白占 12 个 active 名额。
3. `Action::Redispatch` 也不能用来预建或重跑云单：`timeout_seconds` 硬编码 `3600`、`device=None` 重走 `select`（`conversation.rs:230`），且 `validate_redispatch`（`cloud/src/service/relay/pm_history.rs:141-159`）要求父单已持久化且处于 `failed`/`needs_review`/`cancelled` 终态。

独立预检记录返回 `preflight_id`，用户关掉页面放弃确认时，10 分钟 TTL 到期由 `sweep` 清理，`GET /api/pm` 快照里自始至终不会出现可被误派的本机候选工单，也不占 12 active 名额。

### 2.4 确认建单：在 `pm_lock` 内创建 `device = CLOUD_TARGET_ID` 的 Ticket

用户点【确认在云端临时环境运行】调用 `POST /api/pm/cloud-runs`（带 `preflight_id`、`idempotency_key`、超额策略选择）。服务端在 `Account` DO 的 `pm_lock`（`cloud/src/service/relay.rs:66`）内串行执行：

1. 重新校验三层开关；校验 `preflight_id` 未过期且属于当前账号与当前用户；校验价格版本与免费时长/单价快照仍有效（若管理员已改价，返回新报价要求用户重新确认，绝不锁旧价展示却按新价暗扣）；原子预占普通派工额度与并发信号量租约；用 D1 `idempotency_key + account_id` 唯一索引做持久幂等去重（突破 `Desk.seen` 只保留最近 128 条的滚动窗口，`store.rs:29`、`lib.rs:263`）。
2. 生成唯一 `cloud_run_id`（UUID）与 `task_id = format!("pm-crun-{}", cloud_run_id_simple)`（≤96 字节、全 ASCII 字母数字与 `-`，通过 `store.rs:117-122` `valid_id`），首跑 `attempt = 1`。
3. 在 `Desk` 中创建一张 `Ticket`：`project = Some(授权项目别名)`、`device = Some(CLOUD_TARGET_ID)`、初态 `State::Queued`（随后按 `cloud_runs` 推进 `Running`），`attention = Some("cloud_run")`。**不经过 `draft.route`/`select_with_history`/`quick_reply`/`steps` 拆单，不产生任何发往本机 WebSocket 的 `Outbound`**。
4. 同事务/同串行步骤在 D1 `cloud_runs` 写入权威行：`run_id`、`task_id`、`attempt = 1`、`root_dispatch_id`、`phase = 'queued'`、`dispatch_state = 'pending_start'`、`org_id`/`account_id`、`repo_id`、`base_branch`、锁定 `base_commit_sha`、目标 `branch_name`、`price_version` 及免费/单价/阈值快照、空 `billing_intervals`、墙钟兜底 `hard_deadline_at` 与对齐的 `Ticket.expires_at`、`created_at`。
5. 确认后 `Desk` 里这张 `Ticket` 的 `device` 已经是 `Some(CLOUD_TARGET_ID)`，因此 `snapshot` 不会给它附 `choices`；未来服务端还要在 `pm_request` 拦截对云工单的外部 `Action::Choose`（见 2.8 与第十一章）。

`Desk` 里得到这张 `Ticket` 后的完整端到端时序（10 步串起数据流与控制流）：

1. 用户在确认卡点选“在云端临时环境运行”并点确认 → `POST /api/pm/cloud-runs`（浏览器同源鉴权）携 `preflight_id` 与 `idempotency_key`；
2. `Account` DO 获取 `pm_lock`，复核三层开关、预检 TTL、价格快照与 D1 幂等键，预占普通派工额度与并发信号量租约；
3. 窄构造器建 `Ticket`（`device = Some(CLOUD_TARGET_ID)`、无本机 `Outbound`）+ D1 写 `cloud_runs`（`phase='queued'`、`dispatch_state='pending_start'`），提交落库；
4. `Account` 触发 `CloudRun` DO（`idFromName("cloud-run:" + cloud_run_id)`）启动流程，同时写持久启动指令供 `pm_alarm`/`sweep` 对账补投；
5. `CloudRun` DO 在 `start()` 前按顺序注册出站拦截（拒 80 → 白名单 443 → 兜底 `*`）与代理 token 映射，调用原始 JS `start({image, instance, enableInternet:false})`；
6. `CloudRun` DO 轮询 `get_tcp_port(port)` 的 `/healthz` 直到握手成功并做出站自检（失败判平台故障 0 计费销毁），拉取锁定 `base_commit_sha` 代码下发 `/workspace`；
7. 容器 agent 在独立进程组执行 setup 与任务命令，输出分块流式经 DO 写私有 R2；模型推理在容器外网关侧跑、只看 ≤32 KB 有界输出，需要审批时发 `ApprovalRequest`；
8. `CloudRun` 将 `TaskStatus`/`ApprovalRequest`/`ApprovalClosed` 经 `ACCOUNTS` 内部路由发回 `Account` 的 `pm_cloud_event`（持锁、一帧一容错喂 `pm_reply_locked`）；用户批准走 `Action::Decide` 跳过 `self.socket` 并把 `ApprovalDecision` 写持久指令投递回容器；
9. 任务完成后，平台验证器在原生干净 checkout 独立重跑测试并自签收据、跑 `evaluate_acceptance` + `summarize`，结果经 `WorkResult`（`ticket_id = PM task_id`）回流 `Desk` 判定六态；
10. 平台侧受信推送器推 `refs/heads/kiana/ticket-<task_id>-a<attempt>` 并用 REST 建 Draft PR，链接写 `cloud_runs`（不进 `receipt`），随后按收尾流水线停表、吊销 token、drain 存 WIP 到私有 R2 并销毁容器落 `destroyed_at`。

在 `Desk` 里得到这张 `Ticket` 的未来实装二选一：

- **方案 A（首选，推荐）**：在 `kiana-pm-core` 增加一个窄公开方法（**只加函数、不加任何 serde 字段**，原生与 wasm 行为一致）：
  `pub fn create_external_ticket(&mut self, task_id: String, objective: String, project: String, acceptance_criteria: Vec<String>, access: Access, network: bool, external_device: String, wall_clock_ms: u64, now: u64) -> Result<(), Error>`
  内部复用 `self.new_ticket(&task_id, &objective, &draft, now)`（`draft.device = None`，`timeout_seconds` 折算为合法范围）的 `validate_brief` 校验和 12 active 检查，然后显式覆盖 `ticket.device = Some(external_device)`、`ticket.attention = Some("cloud_run".into())`、`ticket.expires_at = now.saturating_add(wall_clock_ms)`（自行校验 `wall_clock_ms` 在允许范围内，不依赖 `timeout_seconds` 上限），`self.tickets.push(ticket)` 并写一条不含代码内容的会话提示，返回 `Ok(())`（不返回本机 `Outbound`；云启动由 `cloud_runs` 对账驱动）。为什么必须加这个窄方法：现有公开入口 `apply`/`apply_advised` 只接受 `Action` 枚举，而 `choose`（`conversation.rs:372`）要求 `ticket.device.is_none() && state == Queued` 且走本机 `select`，外部调用方无法在不触发本机选机的前提下直接建一张绑定外部目标的 `Ticket`。
  **过 `report_unused` 的要求**：`scripts/report_unused.py --check` 要求每个新增 `pub fn` 在根 workspace 非 import 代码（含 `src`/`tests` 下的真实调用标识符）中有调用方。因为 `cloud/` 不在根 workspace，只在云端调用会被判未使用，所以**必须在 `kiana-pm-core` 的 `crates/kiana-pm-core/tests/` 集成测试或 `crates/kiana-pm-core/src/tests.rs` 单元测试中真实调用 `create_external_ticket`**（验收时也在 `kiana-pm-core/tests` 调用方核对），断言其 `device`、`expires_at`、无本机 `Outbound` 与 12 上限行为。
- **方案 B（`kiana-pm-core` 一行不改的备选）**：在 `Account` 内写调用方包装 `LockedStore<'a>(&'a Account, Desk)`，在已持有 `self.pm_lock` 时预载 `Desk`，用 `Action::Message` 调 `core::apply_advised(&LockedStore, &[], request, now, None)`——`devices` 传 `&[]` 使 `draft.route` 必走 `Err("no_eligible_device")` 而不会误派本机；预检已排除 `quick_reply` 触发词和 `@` 多行文本，保证恰好建 1 张 `pm-<request_id>-0` 工单；`LockedStore::save` 先不写库，拦截内存 `Desk` 把该 `task_id` 的 `ticket.device` 改为 `Some(CLOUD_TARGET_ID)`、`attention` 改为 `"cloud_run"`，再调真实 `Account::save` 提交 D1。取舍：优点是完全不改核心 crate；缺点是依赖 `pm-<request_id>-0` 内部命名约定、绕过 `draft.route` 正常语义且需仔细防 `quick_reply` 漏网。故首选 A，B 仅在评审要求核心零改动时采用；两案都不产生本机 `Outbound`、不走 `pm_request` 的 `send_job`。

### 2.5 为什么每个 attempt 用专用 `CloudRun` DO，以及容器内跑什么

Cloudflare 每个 DO 实例的 `state.container()`（`worker::durable::State::container()`，worker-0.8.7 `durable.rs:281-283`）只绑定**该 DO 实例对应的那个容器**。如果把容器挂在 `Account` DO 上，同一账号的多个并发云工单会共享同一个容器，文件、进程和网络互相可见，直接违反“每张工单一个全新的隔离环境”。因此每个活跃 `(run_id, attempt)` 对应一个专用 DO 实例 `CloudRun`（binding `CLOUD_RUNS`，`idFromName("cloud-run:" + cloud_run_id)`），持有自己的 `self.state.container()`、DO alarm、phase 状态机、DO storage 步骤幂等记录，并通过内部鉴权调用向 `Account` DO 回报 PM 事件。

容器镜像为固定 digest 的 `linux/amd64` 镜像（CF Containers 只支持 `linux/amd64`），entrypoint 启动原生控制代理 `kiana-cloud-agent`（Rust 原生二进制，复用 `kiana-tools` 的 `ExecutionEnv`/`LocalExecutionEnv` 或下沉共用的进程组管理模块，遵守 `CancellationToken` 取消传递和 `LocalSet`/`!Send` 边界）。agent 监听容器内固定 TCP 端口（如 `8080`），只接受携带本 attempt 专属 bearer capability 的请求。该 capability 由 `CloudRun` DO 生成并经受控通道交给 agent 进程；它的权限范围**仅限控制这一个一次性容器内的命令执行与文件读写**，不能换 GitHub token、不能调模型网关、不能访问平台其他接口——即使容器内恶意 root 脚本读到它，也只能操作这个即将销毁的容器自身。

主控通道用 `get_tcp_port(port)` 返回的 `worker::Fetcher` 发 HTTP，而不用 `exec`：worker 0.8.7 typed `Container` **没有 `exec`**，有 `get_tcp_port(u16) -> Result<Fetcher>`。通过 HTTP 可提交命令、流式分块读取 stdout/stderr（限长落 R2，不撑爆 DO 128 MB 内存）、取消进程组、查健康与导出 patch/bundle。这也绕开了 CF `exec` 的已知陷阱（官方文档与 workerd 源码事实，未在本账号实测）：取消/HTTP 断连不杀容器内进程、`kill()` 只杀直接子进程、`process.output()` 把输出全量读入内存、生产 `exec` 只继承 `PATH`。容器内每条命令由 `kiana-cloud-agent` 在独立进程组（`setsid`）运行，取消时 `killpg` 杀整个进程组并配合 `timeout --kill-after=<grace>`（建议宽限 5 秒可配）兜底，杜绝孙进程残留；HTTP 流 EOF 不等于命令结束，必须等退出码/完成标记文件。

**模型推理放在容器外**：模型循环（#185 多步推理）与模型 API key 留在 `CloudRun` DO / 账号模型网关侧（#180 网关计量 token；BYOK 按 #174 不收平台 token 费）。模型只看到执行工具返回的有界输出（单命令头尾截断合计 ≤32 KB）和审批结果，**从不接触 GitHub token，容器内也没有任何模型 API key**。因此容器白名单里不需要、也不允许放模型 API 域名（`api.anthropic.com`、`api.openai.com` 等），杜绝沙箱内脚本偷模型 key 或刷用户 token（与 Anthropic Managed Agents 官方“不要把 API key 交给 agent”的安全建议一致；外部官方参考，查阅 2026-12-26，未在本账号实测）。

### 2.6 控制流、数据流与事件回流闭环

控制流与数据流分离：

| 流 | 路径 | 关键保证 |
| --- | --- | --- |
| 控制流 | 用户浏览器 → `POST /api/pm/cloud-runs` → `Account` DO（`pm_lock`）→ 窄构造器建 `Ticket`（`device="cloud-ephemeral"`）+ D1 `cloud_runs`（`pending_start`）→ `CloudRun` DO（stub 即时触发 + `pm_alarm`/`sweep` 对账补投）→ `get_tcp_port(port)` HTTP 调 `kiana-cloud-agent` | 启动/取消指令以持久 `dispatch_state` 与 `cloud_run_commands` 为准，不依赖内存 `out` 或 `send_job` |
| 代码进入容器 | 平台侧从 GitHub 拉取授权 `repo_id` 的锁定 `base_commit_sha`（或在 `network:false` 时经 DO → `get_tcp_port` 受控 HTTP 分块下发源码归档）→ `/workspace` | 容器不直连公网拿代码；只拉授权仓库与锁定 SHA |
| 产物交回 | 容器导出 diff/patch/commit 包 → 平台侧受信推送器（容器外）推到 `refs/heads/kiana/ticket-<task_id>-a<attempt>` 并调 REST 建 Draft PR；日志/WIP 经 `CloudRun` DO 的 R2 binding 写私有 R2 | 项目文件绝不进入 `Ticket.receipt`、普通 `conversation` 或 `pm_console_messages` |

**事件回流路径**：所有云事件（`CloudRun` DO、验证器、推送器）都通过 `ACCOUNTS` stub `get_by_name(&account_id)` fetch `Account` DO 的内部路径 `/pm/cloud-event`，由新增的 `Account::pm_cloud_event` **持有 `pm_lock`** 处理。为什么必须这样：在别的 DO 里直接调 `core::receive` 并把别的 DO 的 `self` 当 `Store`，读写的是那个 DO 自己的 `history_namespace = self.state.id().to_string()`（`cloud/src/service/relay/pm_history.rs:21-22`），写的根本不是 `Account` 的账本行；绕过 `Account` 直接改同一 D1 `desk` 键又脱离 `pm_lock`，并发读-改-写互相覆盖且不触发 `changed()`/通知。内部路由安全：不能只信 `X-Kiana-Account`/`X-Kiana-Expires` 自报头（`cloud/src/service/relay.rs:201-211` 只校验它们是合法 UUID 和未过期时间）；内部 fetch 路由须校验来自本脚本 `ctx.exports` loopback（`props` 带内部标记）或公网不可达的内部 Service Binding，并在 `Account` 侧核对 `cloud_runs` 归属与该 `task_id` **当前有效 `attempt`**，拒绝旧 attempt 迟到事件污染新 attempt。

`pm_cloud_event` 对三类事件的处理：

1. **复用 `pm_reply` 的状态与审批回流**：把现有 `pm_reply`（`cloud/src/service/relay/pm.rs:625-666` 一带）拆成“公开持 `pm_lock` 包装函数 + 锁内 `pm_reply_locked` 内部函数”，避免同 DO 重入 `pm_lock` 死锁。`CloudRun` 上报的 `TaskStatus(Running)`、`ApprovalRequest(card)`、`ApprovalClosed { request_id }` 包装成 `WorkMessage`，调 `.frame(task_id)`——真实位置在 `crates/kiana-protocol/src/mesh_sync/relay/work.rs:109-116`，签名为 `pub fn frame(&self, task_id: impl Into<String>) -> Result<MeshWireFrame, MeshRelayWireError>`，**返回 `Result`，必须处理 `Err`**（序列化失败映射为内部错误/400 `invalid_request`，不伪装成功）——得到 `Frame::StreamChunk` 后喂给 `pm_reply_locked`。这样完整复用 `core::receive` 与 `pm_reply` 原有的 `ApprovalClosed` 审计（写 `actor_kind: "executor"`、`outcome: "closed"` 到 `pm_console_approval_decisions`）。若绕过 `pm_reply` 直接调 `core::receive` 喂 `ApprovalClosed`，就会丢掉 `pm.rs:646-665` 的关闭审计。
2. **ID 一致性强约束**：`delivery.rs:12-18` 的 `bind()` 在首次收到帧时锁定 `ticket.ticket_id`，之后所有消息的 `ticket_id` 必须一致；`TaskStatus` 与 `ApprovalRequest` 还要求 `project` 等于 `Ticket.project`（`delivery.rs:26,38`）。本机执行端填的是本地组合票据 UUID（`executor/tickets.rs` 的 `entry.ticket_id`），云端若照抄会绑定错位。因此规定：云端发往 `Desk` 的 `TaskStatus.ticket_id`、`ApprovalRequest.ticket_id`、`WorkResult.ticket_id` **一律等于外层 PM `task_id`**（即 `Ticket.ticket_id`）；`ApprovalRequest.request_id`、`ApprovalRequest.run_id` 与完成回执 `receipt["runId"]` 都是合法 `store::valid_id` 字符串（1..=96 字节，ASCII 字母数字加 `_-.`，`store.rs:117-122`）；`card.work_id >= 1`；`card.expires_at > now`，且**全系统时间戳统一 Unix 毫秒 ms**（与 `delivery.rs:42` 的 `now` 单位一致）。
3. **一帧独立容错，绝不整批回滚**：`Desk::receive`（`delivery.rs:186-260`）对不同异常行为不同：找不到 `task_id`（`:195`）返回 `Ok(false)`；`t.device != device`（`:197`）返回 `Ok(false)`；已过期 `expires_at <= now` 返回 `Ok(false)` 不 commit；已 `Cancelled` 只把第一张 `TaskResult` 记入 `late_result`（`:202-237`）；非 active 状态返回 `Ok(false)`（`:239`）；格式错误/状态冲突/`Full` 返回 `Err`。`core::receive` 内部用 `?` 时一旦某帧 `Err` 整次不 commit（`store.rs:133`）。因此 `pm_cloud_event` **一次只喂一帧，逐帧独立捕获 `Result`**：单帧 `Err(Invalid/Conflict/Full)` 只写入 `cloud_run_events` 审计表（`reason_code = dropped_frame:<具体原因>`）并继续处理后续帧，绝不让一条旧审批卡拖垮同批的进度和终态。终态/分支/PR/费用同步写 `cloud_runs` 权威字段，即使 `Desk` 因超时或取消丢弃了回执，用户在云端详情接口仍能看到完整真实结果。

### 2.7 超时、取消与对账补投

- **墙钟对齐**：`Ticket.expires_at` 在 `new_ticket` 建单时只算一次，`dispatch`/`choose` 不刷新它（`conversation.rs:440`），包含排队、审批、运行全部墙钟时间，**绝不能当计费器或运行预算秒表**。设计让云端墙钟硬上限 `hard_deadline_at`（管理员配置的很大安全兜底值，建议 24 小时量级，具体待拍板）与 `Ticket.expires_at` 对齐为同一时刻。
- 到期时 `Desk::expire`（`delivery.rs:308-340`）把 `Ticket` 置为 `NeedsReview(attention="expired")`、清审批卡，并在 `device` 有值时产出 `Frame::TaskCancel` Outbound；而 `pm_alarm` 里 `let _ = self.send_job(&job).await` 会吞掉错误（`pm.rs:675-677`），`send_job` 的 `TaskCancel` 分支先查 `route/<digest>` 查不到直接返回 `Err(EXPIRED)`（`pm.rs:569-579`）。
- 因此明确规定：① `Account` 发往 `CloudRun` 的所有控制指令（启动、取消、超时停止）都写持久 `cloud_runs.dispatch_state`（`pending_start`/`starting`/`running`/`stop_requested`/`stopped`）和 `cloud_run_commands` 表，靠 `CloudRun` DO stub 即时触发 + `Account` 的 `pm_alarm`/`sweep` **对账补投**，绝不依赖内存 `out: Vec<Outbound>` 或 `send_job` 成功。注意 `sweep` 的 alarm 续期（`cloud/src/service/relay.rs:491`）目前只在 `alive` 为真时每分钟续 alarm——未来实装**必须把“存在非终态云单或未投递云指令”计入 `alive`**，否则空闲账号 alarm 停摆后无人补投。② 对 `out` 中 `job.device == CLOUD_TARGET_ID` 的 `TaskCancel`（例如 `Desk::expire` 产生），在 `send_job` **之前截获**：若 `cloud_runs` 未进入终态/停止中，说明是 `hard_deadline_at`/`expires_at` 墙钟到点，触发正常的超时收尾流水线（保存现场后销毁）；此时 `Ticket` 已被 `expire` 置为 `NeedsReview(expired)`，符合现有“超时进入复核”语义（`17-account-pm.md:51`），后续不篡改该终态，完整结果写 `cloud_runs` 详情与 `late_result` 审计。
- **用户主动取消**：主入口是专用幂等端点 `POST /api/pm/cloud-runs/{id}/cancel`。它不依赖 `Action::Cancel`（`cancel_ticket` 对过期/非 active 工单会因 `self.active` 检查报 `Conflict`，见 `lib.rs:288-292`、`conversation.rs:291`）。取消处理顺序：先在 `Account` 侧把 `cloud_runs.dispatch_state` 原子置为 `'stop_requested'`、写 `cancel_requested_at` 并触发 `billing_stopped_at` **停表**（计费以 `CloudRun` 收到停止标记落 `billing_stopped_at` 为准，取消接口同步通知 `CloudRun` 停表；若 `CloudRun` 暂不可达由对账 alarm 立即补投），然后走 drain+销毁。同时在 `pm_request` 拦截指向 `device == CLOUD_TARGET_ID` 的 `Action::Cancel` 转发到同一幂等取消函数：即使 `Desk` 的 `apply` 返回 `Conflict`，只要 `cloud_runs` 已受理取消就向用户返回当前取消状态（成功语义），不报误导性错误。`pm_request` 顶部和 outbox 循环对 `CLOUD_TARGET_ID` 的 Outbound **全部在 `send_job` 之前截获分流**，绝不走 `self.socket` 或本机 `route` 逻辑。

### 2.8 审批决定（`Action::Decide`）闭环与可靠投递

1. **跳过 `self.socket`**：现有 `pm_request` 对 `Action::Decide` 在 `cloud/src/service/relay/pm.rs:485-486` 先执行 `let target = ticket.device...; self.socket(target)?;`。云目标没有设备 WebSocket，`self.socket` 会返回 409 `device_offline`（`cloud/src/service/relay.rs:164-170`），根本走不到 `apply_advised`。未来实装改为：当 `target == CLOUD_TARGET_ID` 时跳过 `self.socket(target)?`。
2. **用户审批审计与现状完全一致**：保留 `pm.rs:487-499` 在 `apply_advised` 之前的 `approval_seen` 预查（在 `Desk::decide` 把卡片从 `ticket.approvals` 移除前取出 `card.tool`）；提交成功后沿用 `pm.rs:517-535` 的审计写法：`actor_kind` 为 `"browser"` 或 `"device"`（受 `cloud/migrations/0019_pm_approval_history.sql:8` CHECK 约束），`outcome` 为 `decision` 序列化字符串 `"once" | "ticket" | "deny"`（CHECK 允许 `'once','ticket','deny','closed'`，此处绝不写 `closed`），`tool` 来自预查，`executor_device` 记 `CLOUD_TARGET_ID` 或 `None`。**不在 outbox 阶段补写用户审批审计**——outbox 里的 `ApprovalDecision` 只有 `request_id/decision/reason` 没有 `tool`（`delivery.rs:292-298`），且 `pm_console_approval_decisions` 主键 `(desk, task_id, request_id)` 配 `INSERT OR IGNORE`（`timeline.rs`/`0019` SQL），重复写要么被忽略要么写错行。
3. **投递 `ApprovalDecision` 到容器**：服务端在 `apply_advised` 成功提交后，把 `{request_id, decision, reason}` 作为持久指令写入 `cloud_run_commands`（带唯一 `command_id`、投递与确认状态），由 `CloudRun` DO 取出通过 `get_tcp_port` HTTP 投递给容器 agent，并等 agent 回 `ApprovalClosed`（或取消/超时关闭时由 `CloudRun` 主动发 `ApprovalClosed` 经 `pm_reply_locked` 回流，把剩余审批卡关掉）。同时在 `pm_request` 的 outbox 截获中识别 `Frame::StreamChunk` 里 `WorkMessage::parse` 为 `ApprovalDecision` 的帧也路由到同一持久队列（按 `request_id` 幂等去重），保证用户点了批准容器一定收得到、卡片不会永久挂起。
4. **外部 `Action` 保护**：`pm_request` 服务端入口拒绝客户端直接对云工单发 `Action::Choose`（无论 `confirmed` 真假或指定什么本机 `device`，返回 409 或 400 引导用云端入口），拒绝 `Action::Redispatch` 指向云工单（引导用云端重跑端点），`Action::Cancel` 转云端幂等取消，`Action::Decide` 走上述放开后的正常路径。老客户端能正常显示云单进度和审批卡并批准/拒绝/取消。

### 2.9 续跑与重跑：每次新 attempt 新建 `task_id`

`Desk::new_ticket` 拒绝重复 `task_id`（`conversation.rs:417-419`）；`Desk::receive` 用 `.iter().find(|t| &t.task_id == id)` 只找第一张同 `task_id` 工单（`delivery.rs:191-195`），且非 active（`Cancelled`、`NeedsReview`、`Failed`）或已过期的工单不更新状态。因此**每一次续跑、重跑、超时后新起 attempt，都必须生成全新的 `task_id`、新的 `run_id`/`cloud_run_id`、新的专用 `CloudRun` DO 和全新容器，并新建一张 `Ticket`（`device = CLOUD_TARGET_ID`）**。

`cloud_runs` 表对 `(root_dispatch_id, attempt)` 加唯一约束、对 `task_id` 加唯一约束，`root_dispatch_id` 贯穿同一根派工的所有重跑/续跑。前端聚合展示同一 `root_dispatch_id` 下各 attempt；建完新 attempt 的 `Ticket` 后可选调用现有 `link_redispatch(parent_task_id, new_task_id)`（`pm_history.rs:163`）写入 `pm_console_redispatch`（注意它要求 `child_id` 已存在于 `pm_console_tickets` 行，须在 `Ticket` 落库后调用）。绝不裸用 `Action::Redispatch`。

## 三、每张工单的隔离边界与结果交回（分支 / Draft PR）

- **计算与文件隔离**：每个 attempt 一个全新 CF Container microVM（`linux/amd64`、无 swap、独立 rootfs、独立 `/workspace`、独立进程命名空间与临时 `HOME`），不复用上一工单容器，不挂跨工单共享可写卷。不靠 `sleep` 保现场（官方文档：sleep 后下次 start 默认根盘重置回镜像），不把 `snapshotContainer` 当默认跨单恢复机制（官方参考：快照上限 20 GB、30 天 TTL、只拍可写根文件系统不含进程内存、绑定原镜像，且 `ctx.container.images` 之外的 Worker API 无 list/delete 快照方法；官方参考快照，查阅 2026-12-26，实装复核）。
- **缓存隔离**：不跨工单、不跨账号共享可写包缓存与构建缓存，防恶意工单污染 `node_modules`/`cargo` 缓存或 `.cargo/config` 投毒。镜像层只含只读公共工具链，不含任何私有仓库代码或密钥。
- **身份不可伪造**：容器内所有进程具备 root 同等能力（官方 limits/local-dev 文档：`durable_object` policy 下 `exec({user})` 不提供权限隔离）。因此**容器请求自带的 `X-Account-Id`、`X-Run-Id` 或任何 HTTP header 一律不作为授权身份**。出站拦截 handler 的身份来自代理侧注册时绑定的 `props`（DO 把 `run_id`/`cloud_run_id`/`binding_role` 绑进 loopback `props`，容器内进程改不了 `props`）；`CloudRun` DO 调容器 agent 用本 attempt 专属 bearer capability；agent 只通过 `get_tcp_port` 通道可达，不暴露公网端口。
- **仓库边界**：项目别名（`valid_alias` 1..=40 ASCII，`lib.rs:67-73`）在账号设置中**预先由用户绑定到唯一授权 GitHub `repo_id` 与允许基准分支**（存服务端绑定表），`Ticket.project` 仍放 ASCII 项目别名。模型、工单正文、relay payload **都不能直接传任意 `repo_url` 或本地路径**。拉代码锁定 `base_commit_sha`（40 位 hex），checkout 后校验 `git rev-parse HEAD == base_commit_sha`，不符立即失败销毁，绝不回退默认分支。
- **权限与网络组合校验**：预检按 `crates/kiana-pm-core/src/routing.rs:45-52` `permits` 规则校验并给明确中文原因——`network: true` 必须搭配 `access == Execute`（`conversation.rs:332-333` 同一限制），而非笼统报 `Conflict`。需要联网装依赖的任务在确认卡如实显示“执行权限 + 联网（仅限白名单）”，绝不伪装成只读。`access == Read` 且 `network == false` 的云端任务可做离线只读检查，但说明容器本身具备 shell 环境、只是工单权限策略禁止网络与写交付。
- **Setup 与执行分离**：环境准备（checkout、依赖安装）任一非零退出立即终止，保存日志后销毁，**绝不带着残缺环境交给 agent 继续跑**（对比 GitHub Copilot `copilot-setup-steps.yml` 失败会跳过剩余步骤继续跑的做法）。仓库自带的 agent 配置/skills/MCP/hooks（如 `.mcp.json`、`.claude/settings.json` hooks）默认**不自动启用**或按 Workspace Trust 处理；初始化/setup 脚本只来自服务端管理员模板或锁定在 `base_commit_sha` 的可信配置，不从不可信 PR head 读取。

## 四、凭据：短期、最小权限、三禁原因与具体注入机制（只设计不实装）

### 4.1 选型与最小权限

首选 **GitHub App installation token**：有效期 **1 小时（TTL 3600 秒）**，可按 `repositories: [<repo_id>]` 限定到唯一授权仓库，权限按细粒度 `contents`/`pull_requests` 勾选。GitHub App 私钥存 Worker Secret/密钥存储，**绝不进入容器**；用私钥签 JWT 调 GitHub API 换 installation token（exchange）**全程在平台侧 Worker/DO 完成**，绝不在容器内做 OAuth exchange。用户 OAuth token 或 fine-grained PAT 只作备选，且只在服务端加密保存与使用。

权限切分：

- **容器内连一枚真 GitHub token 都不放（零 token 目标）**。容器内 `git fetch`/`git clone` 只调 `git-upload-pack` 只读接口，由出站代理在出口补 `contents: read` 的 installation token（代理侧保管并在剩余有效期 <5 分钟时自动重签续期，长任务不中断）。容器内禁止直接 `git push`（`git-receive-pack` 一律 403，理由见 5.1）。
- **`contents: write` 与 `pull_requests: write` 只授予平台侧受信推送器**（容器外服务组件）：仅推服务端固定 `refs/heads/kiana/...` 分支（代码内固定 ref 模板、不 force push）和创建 Draft PR。这枚写权限 token 只在平台侧 Worker/DO/原生推送器内存里使用，从不发给容器。平台侧持写权限本身列入拍板项 5 待用户批准。

### 4.2 注入机制：出站代理覆写 `Authorization` + dummy `credential.helper`

1. 容器内 `.gitconfig`（或每次 `git -c` 传入）配置 `credential.helper` 为内存 shell 片段，输出固定**无秘密占位值**（如 `username=x-access-token`、`password=kiana-placeholder`），不落 `.git-credentials` 文件；同时设置 `GIT_TERMINAL_PROMPT=0`，防止 git 401 时挂起等待 stdin 密码输入而空烧计费时长。
2. `remote.origin.url` 配成干净的 `https://github.com/<owner>/<repo>.git`——不含 `user:pass@` userinfo，不配 `http.extraHeader` 真 token。交付前服务端检查 `git config --local --list` 断言其中无凭据字符串。
3. 容器到 `github.com:443` 的 HTTPS 请求经 `interceptOutboundHttps("github.com", github_ro_fetcher)` 进入平台代理 handler（`props` 带 `run_id` 与 `binding_role = "github_ro"`）。handler 依次校验：① `url.protocol === "https:"`；② 规范化 `url.hostname === "github.com"`；③ 解析 `url.pathname` 与查询参数，匹配 Git 只读接口白名单——只允许该 `run_id` 绑定的那个 `<owner>/<repo>`（例如 `^/<owner>/<repo>(\.git)?/(info/refs|git-upload-pack)$`，且 `info/refs` 查询参数只允许 `service=git-upload-pack`；`git-upload-pack` 只允许 POST 到该精确路径）。不在列表一律 403。**注意**：官方文档提醒 `request.url` 的 host 来自容器可控的 `Host` 头，所以代理**绝不把客户端给的任意 URL/Host 直接转发**，而是主动构造 `https://github.com` + 已校验 path/query 的新 `Request` 发给上游。
4. 代理在内存/服务端存储按 `run_id` 取出只读 installation token，构造新的 `Headers`（只拷贝必要请求头，剥掉容器传来的 `Authorization`/`Cookie`），整体设置 `Authorization: Basic base64("x-access-token:" + token)`（或 Bearer，具体以实装对 GitHub git HTTPS 验证为准并标未实测），发上游时设 `redirect: "manual"`——30x 原样返回给容器，绝不自动跟随跨域重定向把注入后的 `Authorization` 带到别的域；即便容器自己跟随跳转到非白名单域，也会再次进入拦截器过白名单校验。

### 4.3 为什么不用占位符字符串替换，也不把真 token 给 helper/挂载文件

- **占位符字符串替换失效**：git over HTTPS 用 Basic 认证，线上字节是 `Basic base64("x-access-token:占位串")`。占位串被 Base64 编码后**不以明文子串出现**，代理做简单字符串替换匹配不到；若本地用 secret 做 HMAC 签名（如 SigV4）在占位符下签名同样无效（Anthropic Managed Agents Vault 文档也因此只支持 verbatim 原样发送 secret，外部参考未实测）。所以最可靠的方式是代理侧直接构造正确的 `Authorization` 头。
- **真 token 放内存 helper 或临时挂载 tmpfs 文件也不安全**：虽然不落持久磁盘、随容器销毁消失，但容器内 agent 命令与不可信仓库脚本（`npm` postinstall、`build.rs`、Makefile 等）通常以 root 运行。root 可执行 `git credential fill` 直接向 helper 索取真 token、读取挂载的 tmpfs token 文件，一旦拿到真 token 就能绕过仓库 ACL 去操作该 token 权限内的一切（例如推到其他有权限的仓库），或通过 Base64/分片编码外带绕过日志脱敏。临时挂载内存凭据文件仅作为未来特殊非 Git 场景经用户单独拍板的备选，并须明示残余风险。

### 4.4 三禁位置的逐条原因（环境变量、命令行/日志、模型上下文）

- **禁放环境变量（也禁用 `ContainerStartupOptions::add_env` 注入凭据）**：同容器子进程默认继承环境变量，root 还能直接读 `/proc/<pid>/environ`——任何 `npm postinstall` 或构建脚本都能一把读走；崩溃 dump、`env` 调试输出、`ps e` 会把它带进日志。平台 `env` 另有单变量 16,000 字节、总量 640,000 字节的官方参考上限；且 worker 0.8.7 `ContainerStartupOptions` 的 `From` 转换会把非空 `env` `delete_property` 删掉（源码核对，未编译复现）。
- **禁放命令行、remote URL 与普通日志**：`git clone https://x-access-token:TOKEN@...` 或 `-c http.extraHeader=...` 会进入 `ps` 进程列表、shell `set -x` 回显、`.git/config` 的 `remote.origin.url`、报错堆栈和构建日志。日志脱敏挡不住 Base64、URL 编码、分片折行输出，而日志一旦落 R2 或 Workers Logs，保留时间远长于 token 1 小时寿命、可读人员范围也更大。普通 `Ticket.receipt` 本来就不含日志和命令参数，必须保持。
- **禁进模型上下文**：进入模型上下文的内容会发给模型服务提供商、写进会话历史与压缩摘要并持久化，违背短期最小暴露原则；仓库内恶意文件/注释中的提示注入可诱导模型把上下文里的 token 复述到源码、commit message、PR 描述或外发请求里。所以模型循环放容器外，token 由代理在出口补，模型只下达“执行 git fetch”等工具意图。
- **明文挂载文件同理**：容器 root 可读挂载文件本体与外带，故不把明文 token 文件挂进容器。

### 4.5 吊销联动

用户取消、管理员关功能、工单终态或销毁流程启动时，**第一步就在代理侧删除 `run_id → token` 注入映射与推送授权**（后续携带该 `run_id` 的代理请求立即 403），并主动调用 GitHub revoke installation token 接口吊销。代理侧即时吊销比等 1 小时自然过期可靠得多。

## 五、结果交回（分支或 Draft PR）与交付兜底细节

### 5.1 为什么容器内不直接 `git push`

git smart HTTP push 的目标分支 ref 在 `POST .../git-receive-pack` **请求体（body）的 pkt-line 协议命令段里**（`old-oid SP new-oid SP refname NUL`），**不在 URL path 里**——所有 push 的 URL 都是同一个 `.../git-receive-pack`。因此只在代理看 URL path 根本拦不住容器内 `git push origin HEAD:main`、删分支或推 tag（Claude Code 的 GitHub 代理能拒 tag/删分支，是因为它解析了 push 命令段）。本设计从根上绕开：容器内 `git-receive-pack` 一律 403 + 平台侧受信推送器。若未来用户拍板允许容器直推，则必须实现 pkt-line ref ACL（只放行 `refs/heads/kiana/ticket-*`、拒 tag/删 ref/非快进）并做专项安全测试——本稿将其列入备选方案拒绝表。

### 5.2 平台侧推送与 Draft PR 规则

- 平台侧受信推送器从容器受控导出改动（`git format-patch --binary` / `git bundle` 含未推送 commit；**零 commit 仓库不用 `git bundle`**，改用文件归档 + 清单哈希）→ 在平台侧受控临时工作区校验 diff、做 **secret scanning**（发现疑似密钥/凭据文件拒绝推送并标需人工复核）→ 用平台侧 `contents: write` token 推送到固定 ref `refs/heads/kiana/ticket-<task_id>-a<attempt>`（ASCII、含 attempt 防碰撞；**不 force push**，非快进或分支已存在且非本 run 创建时报错/换受控后缀交用户确认）。
- **禁推默认分支**（`main`/`master`）、**禁推 tag**、**禁删远端分支**。GitHub App 默认**不申请 `workflows` 权限**（含 `.github/workflows` 改动的 commit 会被 GitHub 拒推，避免 CI 注入）；任务确需改 workflow 时如实报权限不足并引导走人工 PR，不扩大默认权限。
- **Draft PR 由平台侧调 GitHub REST API 创建**（`POST /repos/{owner}/{repo}/pulls`，`draft: true`，`head` 为上述专用分支，`base` 为锁定基准分支），不在容器里跑 `gh pr create`（避开容器内 GraphQL/权限扩散）。PR 正文写明：基线 `base_commit_sha`、执行环境标签 `Cloud ephemeral Linux (amd64)`、逐条验收摘要、云端运行详情链接、被白名单拦截过的域名提示（如有）、跨平台提示（Linux 通过不等于 macOS/Windows 通过）；对外部不可信文本做分隔提醒防审阅者被提示注入。**禁止 auto-merge、禁止自动转 Ready、禁止自审自批**。
- **PR 作者身份**：默认用 **GitHub App bot 身份**（权责清晰，避开“发起人不能 approve 自己 PR”的规则冲突），commit 带 `Kiana-Task: <task_id>` trailer 与 co-author 标识；用户 OAuth 身份作为拍板项 5 的选项。

### 5.3 交付失败不丢成果、零 diff 不造假、普通回执不变

- **push 失败**（非快进、分支保护、GitHub 5xx、超大小限制——含出站请求体 100 MiB 上限等）：状态记 `push_failed`（错误码 `push_failed`），**不建 PR**；已导出的 commit bundle/patch 加密存私有 R2 供限时下载；提供【仅重试推送】（只重跑推送步骤，不重跑容器、不计运行时长费）。超大二进制/仓库注意 Worker `fetch` 请求体限制，必要时分批 commit 推送或走 LFS（标实装验证）。
- **push 成功但建 Draft PR 失败**（403/422/同源 PR 已存在/GitHub 5xx）：状态记 `pr_failed`（错误码 `pr_create_failed`），如实展示**已推送成功的分支名与 commit 链接**，提供【仅重试创建 Draft PR】（幂等：先查该 `head` 分支是否已有 PR，有则直接关联返回；**绝不重跑容器或整个任务**）和【在 GitHub 手动打开】链接。
- **零 diff（零改动）**：相对 `base_commit_sha` 无文件变更且无新 commit 时，**不推空分支、不开空 PR**，如实显示“本次未产生代码改动”，附独立验收结论、完整日志索引与销毁状态（纯只读检查任务验收照跑）。
- **普通回执严格保持原 6 键**：`Ticket.receipt` 仍严格是 `delivery.rs:168-171` 的 **6 个键**：`workId`、`runId`、`checks`、`evidence`、`toolCalls`、`revision`。PR URL、分支名、WIP 包索引、详细日志、计费区间明细全部写 `cloud_runs` 与云端详情接口——既绕开 `deny_unknown_fields`，又守住 ADR-020 `:20`“项目文件、工具执行日志……不应进入普通回执”。

## 六、独立验收：与本机同一标准，验证器可信

### 6.1 本机验收的代码事实

- PM 侧裁判在 `crates/kiana-pm-core/src/delivery.rs:85-182` 的 `finish`：`verified` 要求 `MeshTaskStatus::Completed`、`error_message.is_none()`、`WorkResult.state == WorkState::Accepted`、`receipt["workId"]` 为正整数（`as_i64 > 0`）、`receipt["runId"]` 字符串过 `valid_id`、`receipt["checks"] == "passed"`、`receipt["checkResults"]` 是数组且长度 == `self.acceptance_criteria.len()`，每一项 `status == "passed"` 且 `family` 属于 **7 个族**：`file_exists`、`file_non_empty`、`file_json_valid`、`file_json_exact`、`file_csv_columns`、`file_written`、`tests_passed`。**`receipt["evidence"]` 只被读取 `as_u64()` 存进回执，不影响 `verified`，不虚构“数值 evidence 必填”**。
- 不满足 `verified` 时：若有 `workId/runId` 且 `checks == "failed"` 且存在 7 族中 `status == "failed"` 的行则判 `failed`，否则判 `unverified`；`State::after_run(verified, false, false)` 把非 verified 映射为 `NeedsReview` 并设 `attention = "needs_review"`（`lib.rs:54-64`）——即 ADR-020 的“没有充分证据的结果留给用户复核”。
- 真正执行检查的本机检查器在 `crates/kiana-session/src/acceptance.rs`（`evaluate_acceptance` 在 `:197`）和 `crates/kiana-session/src/personal_home/portfolio/checks.rs` 的 `summarize`（`:41`）。`summarize` 强制 `report.leaves` 的 `criterion`（trim 后）与 `criteria` 逐条 1:1 相等且 `consistent(rows, criteria.len(), report.status)` 成立，否则**返回空 `Vec::new()`**（`checks.rs:44-64`）；空 `checkResults` 到 `delivery.rs:118` 必判不通过（落 `NeedsReview`）。

### 6.2 为什么不能原样塞进 `kiana-pm-core` 或直接在 wasm DO 里跑

`evaluate_acceptance` 用 `std::fs` 读 `workdir: PathBuf` 文件（有界 50,000 字节、拒符号链接），依赖 `kiana_ai::types::JsonValue` 与 `ExecutionRecord`（后者用 `ed25519_dalek` 验签 `ReceiptSigner` 签发的收据，`execution_record.rs:5-8` 引用 `crate::receipt::{ReceiptContext, ReceiptSigner}` 和 `crate::subagent::result::{...}`）。`kiana-pm-core` 位于 L2 且编译进 Worker wasm（也是 `scripts/check_wasm_portability.py` 的 `CORE_CRATES` 之一），把 `acceptance` 放进它会拖入原生文件系统、`kiana-ai` 并改变层号，破坏 wasm 可移植性，也会被 `_layer_errors` 拦下。

区分两个门禁名称：检查文档层号表的是 `scripts/check_architecture.py` 中的 `_layer_errors`（由 `--check-docs` 调用，公式为拓扑排序后 `layers[name] = max((layers[d] + 1 for d in regular_dependencies), default=0)`，只数 `regular_dependencies`）；检查依赖环的是 `--check-dag`（`kiana-session` 已依赖 `kiana-pm-core`，若 `kiana-pm-core` 反向依赖 `kiana-session` 会形成依赖环被 `check_dag` 拦下）。另外 `WorkMessage` 反序列化（含 `parse`/`frame` 链路）若格式非法，在 API 边界映射为 **400 `invalid_request`**；**`503 pm_history_version` 只在快照 `version != 1` 时出现**（`cloud/src/service/relay/pm_history.rs:35-37`），不要因为帧解析失败或字段多余误报 503。

### 6.3 未来下沉到 `kiana-core` 的完整方案与可见性清单

1. **下沉位置**：放进现有 **`kiana-core`（当前 L3，已依赖 `kiana-ai`、`kiana-json` 等；`kiana-session` 已依赖 `kiana-core`）**，新建 `kiana-core::acceptance` 与 `kiana-core::receipt` 模块，**不新建 workspace crate**（避免改 `AGENTS.md` 与两份架构文档的 crate 计数和 `L0..L14` 层号表）。若实装给 `kiana-core` 新增 `regular_dependencies` 导致层号变化，必须同步更新 `docs/wiki/reference/ARCHITECTURE.md` 与 `docs/wiki/reference/ARCHITECTURE_OVERVIEW.md` 中的 `^L\d+` 行并通过 `--check-docs`（`_layer_errors` 要求每个 crate 恰好出现在公式算出的那一层）；实现前核一遍 `regular_dependencies` 保证 `kiana-core` 仍为 L3（当前 `ARCHITECTURE.md:127` 记其依赖为 `kiana-ai, kiana-json`）。
2. **迁移文件与可见性提升清单**：
   - 从 `kiana-session` 迁入纯判定代码：`acceptance.rs` 主体（`AcceptanceStatus`、`AcceptanceFamily`（含 `Undecidable`）、`AcceptanceLeaf`、`AcceptanceReport`、`evaluate_acceptance`、有界文件读取与防符号链接 `open_for_check` 等）、`criterion.rs`、`json.rs`、`execution_record.rs`，以及 `checks.rs` 的 `CheckResult`/`consistent`/`summarize`。
   - 可见性：`CheckResult` 结构体改 `pub` 且字段 `family`、`status` 也改 `pub`（现为 `pub(super)`，`checks.rs:8-13`）；`consistent` 和 `summarize` 改 `pub`；`AcceptanceStatus::combine` 与 `AcceptanceLeaf::status` 改 `pub`（现为 `pub(crate)`，`acceptance.rs:67,145`）；`criterion.rs`、`json.rs` 保持私有 `mod` 或 `pub(crate)`，把 `criterion.rs` 的 `use super::*` 改成显式导入；出现在 `pub` 签名里的 `AcceptanceLeaf` 等类型与字段确保全部 `pub` 且匹配，杜绝 `private_interfaces` lint（clippy `-D warnings` 下会报错）。
   - 收据基础类型：`ExecutionRecord` 依赖的 `ToolReceipt`、`ReceiptStatus`、`matches_json_digest`、`sha256_hex`、`sha256_json` 与 `ReceiptContext`、`ReceiptSigner` 一并下沉到 `kiana-core::receipt`（`subagent/result.rs` 里对 `kiana_core::artifact_store` 的引用搬到 `kiana-core` 内改为 `crate::artifact_store`；`ReceiptSigner::load_or_create` 的磁盘密钥文件读写保留在原生 cfg 模块，避免影响 wasm 编译）。
   - 兼容与 `report_unused`：原 `kiana-session` 模块路径保留 `pub use kiana_core::...` 重导出兼容外部调用，**并且 `kiana-session` 内部非 import 代码必须真实调用下沉后的函数**（例如本机验收调用 `evaluate_acceptance`、`personal_home` 检查调用 `summarize`）。因为 `report_unused.py` 只扫根 workspace 成员并剔除 `use` 行（只有 `kiana-sdk` 与 `sdk_exports.rs` 的 `pub use` 计为 exports），只在 `cloud/`（独立 workspace）里调用、`kiana-session` 只 `pub use` 会被判未使用 pub；所有新下沉的 `pub fn` 都要保证在根 workspace 有真实调用点。
3. **本机侧**：`kiana-session` 的验收调用委托给 `kiana-core::acceptance`，跑在原生执行器里，本机判定行为不变。

### 6.4 云端独立验证器：原生干净 checkout 重跑，不信 agent 自报

验证器**跑在原生进程环境，不跑在 wasm DO 里**（wasm DO 里跑不了 `git`/`cargo test`）。推荐用平台控制的一次性干净验证容器（运行原生验证镜像，与写代码 agent 的工作容器分离；验证计算成本由平台承担，不计用户运行秒数），对交付候选 commit 做独立复验：

1. 在干净 checkout 拉取 `base_commit_sha` + 待验 commit，核验 commit SHA 与导出包哈希；
2. 平台验证器**亲自用受控执行器运行验收测试命令**拿真实退出码与输出，并**用平台密钥自己签发 `ExecutionRecord`**，再调 `kiana-core::acceptance::evaluate_acceptance` 与 `summarize`；
3. **绝不采信写代码 agent 自报的测试输出或旧 `ExecutionRecord`**（容器内 agent/root 可伪造日志、改坏代码后保留旧通过收据，或造符号链接指向 `/etc/passwd` 骗 `file_json_valid`）。文件检查在干净 checkout 根目录内做防符号链接与路径越界检查（`../../etc/passwd` 一律无效）；
4. `summarize` 若返回空 `Vec`，验证器**必须显式记录 `summarize_empty` 错误**并把 `cloud_runs` 标记为验收器异常进入 `NeedsReview`，绝不拿空数组去撞 `delivery.rs` 静默变成 `unverified` 掩盖内部 bug。

### 6.5 `Undecidable` 与自然语言验收的闭环

如实写明现状：`default_check`（`crates/kiana-pm-core/src/conversation.rs:20-39`）在文本不含 `存在`/`有没有`/`exists`/`existence`/`is present` 或提取不到合法文件路径时，返回中文兜底句 `"请人工确认交付内容符合本次要求"`。其切词规则：按**非 ASCII 字母数字且非 `-._/` 的字符**切分 token，token 需 ≤220 字节、不以 `.` 或 `/` 开头、含 `.`、不含 `..`、不以 `.` 结尾才算路径。因此中文文件名（如“确认 报告.pdf 存在”中的中文路径段）会被 ASCII 切词切碎而推断不到正确路径。`criterion` 解析器不认识兜底句，会判为 `Undecidable`，`summarize` 产出 `{"family":"undecidable","status":"unverified"}`，而 `delivery.rs` 只认 7 个英文 family 的 `passed`——**这类条件在本机和云端都不会自动判 `accepted`，只会落 `needs_review`**。

云端闭环规则：

- 预检阶段用共享的 `criterion` 纯字符串解析规则（纯解析不读 `std::fs`，可单独编译进 wasm 或按同一判定规则表校验）逐条检查：每条必须解析为 7 族之一；
- 若用户留空 `acceptance_criteria` 或条件不可判定：云端预检返回 `weak_acceptance`（或预检提示码 `weak_acceptance_inferred`），在确认卡给出可编辑的 `file:`/`tests_passed:` 建议与示例，**用户改写并确认为可判定条件前不能确认云端派工**，绝不静默用 `default_check` 兜底句建单；
- 若未来允许用户显式勾选“本条接受人工复核”，则允许执行后如实落 `NeedsReview`（`verified = false`），**验证器与 `summarize` 绝不伪造 7 族 `passed` 去硬凑通过**（`consistent` 会校验 `combine(rows)` 等于 `report.status`，造假行只会让 `summarize` 返回空 `Vec`）。

### 6.6 组装 `WorkResult` 与“同一验收标准”口径

验证通过后平台适配器构造 `WorkResult { ticket_id: pm_task_id.clone(), state: WorkState::Accepted, receipt: Some(json!({ "workId": platform_work_id, "runId": valid_run_id, "checks": "passed", "checkResults": rows, "revision": rev })) }`（`platform_work_id` 为正整数如 `cloud_runs` 自增 ID；`valid_run_id` 过 `store::valid_id` 且与审批卡 `run_id` 一致），外层 `Frame::TaskResult { status: MeshTaskStatus::Completed, output: Some(json!(result)), error_message: None, task_id: pm_task_id, .. }` 经 `pm_cloud_event` → `pm_reply_locked` 喂给 `Desk`，`delivery.rs` 按同一规则判出 `Accepted`。验证未过则按真实状态构造（`Completed` + `WorkState::NeedsReview`，或 `Failed` + 具体 `error_message`），得出 `needs_review` 或 `failed`，不放宽任何标准。注意 `delivery.rs` 最终读到的 `checkResults` 键名与条数必须与 `acceptance_criteria` 对齐。

#187“同一张工单在本机和云端执行，验收标准相同”的落实口径 = **同一份 `acceptance_criteria` 文本、同一个 `evaluate_acceptance` 判定代码、同一套 7 族 `checkResults` 映射与 `delivery.rs` 裁判**。同时如实说明平台差异：云端容器固定 `linux/amd64`，本机可能是 Windows/macOS/Linux 与 ARM/x86，OS API、路径大小写与原生依赖差异由仓库 CI 或本机复验补充；PR 正文与详情页注明执行平台（此口径列入拍板项 9 确认）。

## 七、网络：默认拒绝、域名白名单与 SSRF 防护（含 Cloudflare 真实机制与精确配额）

### 7.1 `enableInternet: false` 底座与 `network: false` 代码下发

官方文档规定 `enableInternet` 默认是 `false`。本设计启动时显式传 `enableInternet: false`（用 `js_sys::Object` + `Reflect::set` 构造参数，绕开 `ContainerStartupOptions` 删字段问题）。官方 outbound-traffic 规则：**只有在 `enableInternet: false` 下，未被出站拦截器接管的流量才真正出不去**——非 HTTP(S) 流量（SSH 22、裸 TCP/UDP）网络层被拒，DNS 查询也不到公网解析器、不能当数据外带隧道。如果开 `enableInternet: true`，未命中拦截的连接会直接上公网，所以即便工单 `network: true` **也不把 `enableInternet` 打开直连公网**，所有流量仍走 `enableInternet: false` + 出站拦截器。`git config url.insteadOf` 只作把 `git@github.com:` 改写为 HTTPS 的便利性措施（容器 root 能改 git config，安全边界靠 `enableInternet: false`）。

当用户工单 `network: false`：白名单为空，只注册全拒拦截（见 7.2），任何出站域名返回 403 或连接失败。**`network: false` 不代表平台不能下发授权代码**：平台侧在容器外从 GitHub 拉取授权仓库 `base_commit_sha` 的源码归档/git bundle，经 `CloudRun` DO → `get_tcp_port` 受控 HTTP 通道分块传给容器内 agent 写入 `/workspace` 解包（每块几 MiB，吞吐与大小上限标实装实测），**容器本身零外网权限也能拿到代码**。不要在 `start({env})` 里塞代码或 patch（有 16,000/640,000 字节上限）。

### 7.2 `start()` 之前的拦截注册精确顺序与行为真值

官方规则原文含义：`An intercept lasts until the container stops. Register intercepts each time the Durable Object starts the container.`——拦截随容器停止失效，**每次启动新容器都必须重新注册**；运行中注册/替换 handler 立即影响运行中容器，但不断开已建立连接（见 7.6）。

在 `start()` **之前**严格按以下顺序逐个 `await`（返回的都是 `Promise<void>`）：

1. **先注册 80 端口统一拒绝**：`interceptAllOutboundHttp(deny_handler)`。注意它**只有 1 个参数 `binding`，没有 `addr` 参数**，只管 80 端口管不到 443，占 **2 entries**。
2. **再逐个注册所有具体白名单域名**：对每个允许的 host `h` 调 `interceptOutboundHttps(h, https_handler)`（2 个参数 `(addr, binding)`，`addr` 默认只匹配 443，非标准端口写 `host:port`）。**必须在任何 `*` 之前注册完全部具体域名**——官方 Handler precedence 原文：“A hostname intercept registered after the broader rule on the same protocol and port receives no requests. Register specific hostnames first.”
3. **最后注册 443 兜底**：`interceptOutboundHttps("*", https_fallback)`（2 参数，`*` 占 **2 entries**）。对 `network: true` 工单，`https_fallback` 返回 **HTTP 403**（响应体带被拦 `host` 和申请放行提示，不含秘密与内网拓扑），并把被拦域名记入工单时间线展示给用户（快速 403 让 cargo/npm/git 立刻报错改配置，不对 DNS 超时干等烧时长）；对 `network: false` 工单，`https_fallback` 同样是全拒 403 handler。

上述顺序带来的完整统一口径：

- 443 命中白名单 → 进对应 `https_handler`（再做应用层路径 ACL/凭据注入/IP 禁段检查）；
- 443 未命中白名单（含伪造 `Host` 头试图绕 SNI）→ 落到 `*` → **立即 403**；
- 80 端口任何请求 → 落到 `interceptAllOutboundHttp` → **立即 403**（首期不放 80 明文 HTTP 白名单）；
- 裸 IP 的 HTTPS 请求 → 官方原文：“In a container started with `enableInternet: false`, HTTPS requests to a bare IP address fail while a `*` intercept is registered.” → **裸 IP 失败**（防内网 IP 直连）；
- SSH/22、UDP 等非 80/443 HTTP(S) 流量 → `enableInternet: false` 下网络层拒绝（不保证走 403 handler，而是连接失败）。

**启动出站自检（fail-closed）**：注册完拦截、真正下发代码/命令之前，通过 `get_tcp_port` 让 agent 测三项：① `network: true` 时白名单内预期可达域（如 `https://github.com` 只读握手）返回预期响应且证书链正常（验证 MITM CA 生效）；② 一个不在白名单的测试域名请求返回 403 且绝不通外网；③ `169.254.169.254` 与私网 IP 不可达。自检失败立即判 `env_selfcheck_failed`、按平台故障 **0 计费、不扣免费额度**、销毁容器，**绝不带着未生效的网络限制跑仓库代码**。

### 7.3 128 entries 精确算术与 ≤50 域名工程预算

按官方 `durable-object-container` 文档计费：hostname 或通配（**包括 `*`**）= **2 entries**（IPv4、IPv6 各一）；`interceptAllOutboundHttp` = **2 entries**；IP / IP:port / CIDR = **1 entry**；同一域名同时拦 HTTP+HTTPS 是 2 个 target = 4 entries；重复注册同一 target 不额外占条目（替换 handler 语义）。共享上限 **128 entries**。

本设计固定开销：80 全拒 `interceptAllOutboundHttp`（2）+ 443 兜底 `*`（2）= **4 entries**；每个白名单域名只在 443 注册一次 = **2 entries/域名**。工程上限定为白名单域名总数（含内置包管理器预设与 GitHub 域）**最多 50 个**（`50 × 2 + 4 = 104` entries ≤ 128，预留 24 entries 余量）。预检超过 50 个直接返回 `allowlist_too_many`（文案写明需要 `{count}` 个、上限 128 entries、当前设计最多 `{limit}` 个域名），不让运行时才抛错。

### 7.4 域名规范化真值表、包管理器预设与密钥不扩白名单

规范化函数：只接受域名或带 `*.` 的通配（拒绝带 `http://`/`https://` scheme 或路径的输入；端口只准 443 或省略），转小写、去末尾单个 `.`、IDN 经 IDNA/UTS#46 转 punycode（中文域名以 ASCII punycode 匹配，UI 同时显示原名）、拒绝中间嵌套 `*`。handler 比较前校验规范化后 `url.protocol === "https:"`、规范化 `url.hostname` 匹配规则，且结合拦截命中的 SNI/target——因为 `request.url` 的 host 来自 `Host` 头，转发上游时强制用已匹配的注册 host 构造目标 URL，不信自报 `Host`。

| 规则输入 | 请求主机 | 是否命中 | 说明 |
| --- | --- | --- | --- |
| `example.com` | `example.com` | 是 | 裸域精确匹配 |
| `example.com` | `www.example.com` 或 `a.b.example.com` | 否 | 裸域**不隐式放行子域**，需要时显式加 `*.example.com` |
| `*.example.com` | `a.example.com` | 是 | 本设计自定义匹配函数只放行**单级子域** |
| `*.example.com` | `example.com`（根域） | 否 | 通配不含根域；根域要单独列出 |
| `*.example.com` | `a.b.example.com` | 否 | 多级子域不在单级通配内 |
| `example.com` | `example.com.evil.com` | 否 | 后缀字符串冒充无效 |
| 任意 allow | 出现在 `denied_domains` 的主机 | 否 | 显式拒绝列表 `deny` 优先于一切 allow |
| 空自定义列表 | 任意非预设域名 | 否 | 预设也没勾就是零外网，绝不回退 unrestricted |

包管理器预设（显式可勾选域名组，勾选后确认页展示完整最终域名列表，不静默添加；预设由 Kiana 服务端常量冻结维护并记 `allowlist_version` 快照，不动态拉第三方列表）：

- Rust：`index.crates.io`、`static.crates.io`（缺 `static.crates.io` 只能拿索引下不了 `.crate`）、`static.rust-lang.org`；
- Node：`registry.npmjs.org`；Python：`pypi.org`、`files.pythonhosted.org`（缺后者下不了 wheel）；Go：`proxy.golang.org`、`sum.golang.org`；Debian apt（如需）：`deb.debian.org`、`security.debian.org`；
- GitHub 按用途分开：代码拉取只放 `github.com`（代理侧只放行授权仓库 git 只读路径）；归档/API 确需时另加 `codeload.github.com`、`api.github.com`（同样限定路径与只读方法）。

额外约束：**模型 API 域名绝不进白名单**；**添加凭据或密钥绝不静默放宽网络白名单**（反例：Codex Cloud 保存 network secret 会自动把域名加进白名单）——添加第三方凭据时确认页显式展示合并后的最终白名单，新增域名须用户单独勾选确认；包源只读域（`static.crates.io`、`files.pythonhosted.org` 等）代理 handler 只准 `GET`/`HEAD`（禁 `POST/PUT/DELETE` 防外泄），但对 `github.com` **不能一刀切禁 POST**（`git-upload-pack` 走 POST），用精确路径 ACL + 仓库 ACL 收敛。

### 7.5 SSRF、内网与云元数据防护（含防 DNS rebinding）

handler 发上游前解析目标域名 DNS（一次解析），检查解析出的**所有 A/AAAA 地址**，命中任一禁段直接拒绝（即使域名在白名单里）：

- IPv4：`127.0.0.0/8`、`10.0.0.0/8`、`172.16.0.0/12`、`192.168.0.0/16`、`169.254.0.0/16`（含云元数据 **`169.254.169.254`**）、`100.64.0.0/10`（CGNAT/Tailscale 段）、**`168.63.129.16/32`**（Azure 平台虚拟/元数据 IP，现实案例：GitHub Copilot 推荐白名单里曾包含它）、`100.100.100.200/32`（阿里云 DNS/元数据相关内部地址，一并按元数据防护拦）、`0.0.0.0/8`、多播与保留段；
- IPv6：**`::1/128`**、**`fc00::/7`**（ULA 私网）、**`fe80::/10`**（链路本地，含 IPv6 元数据地址）、`::ffff:0:0/96` 中映射的 IPv4 私网/回环地址、多播 `ff00::/8`；
- 用户自定义白名单不允许直接填私网/内网裸 IP 或 CIDR。

防 DNS rebinding：代理解析校验后，理想做法是**连接到已校验的那个数字 IP** 并正确设置 TLS SNI/`Host` 为该合法域名校验证书，或确保底层 `fetch` 不做第二次不受控 DNS 解析。在 Workers `fetch` 无法直接指定 connect IP 的现实下，如实写明：设计通过受控出口/固定解析校验与禁止跟随重定向降低窗口，但 Workers 网络模型下的 IP pinning 可行性列为**实装安全 spike 验证项**，不夸大承诺。所有转发一律 `redirect: "manual"`，30x 原样返回容器，让下一次请求重新过完整白名单与 IP 禁段检查（防跳转到 `169.254.169.254`）。

### 7.6 MITM CA 证书与子进程环境注入（含 rustls 未实测声明）

官方文档：启用 HTTPS 拦截时运行时在容器内生成临时 CA 文件 `/etc/cloudflare/certs/cloudflare-containers-ca.crt`；**必须在 `start()` 之前注册好 HTTPS 拦截**，CA 文件才会在 entrypoint 启动时已存在。

镜像 entrypoint 按官方推荐方式把该 CA 拷入系统信任目录并运行 `update-ca-certificates`（镜像预装 `ca-certificates`）。官方文档指出生产环境 `exec()` 起的进程只继承 `PATH`（本地 Docker 会继承 `start({env})`），且 Node.js 只在进程启动时读 `NODE_EXTRA_CA_CERTS`——本方案虽由 agent 内部 spawn 子进程，同样遵守**每个子进程启动前在干净 env 模板里显式注入**：`LANG=C.UTF-8`、`LC_ALL=C.UTF-8`、`GIT_TERMINAL_PROMPT=0`（git 配置 `core.quotepath=false`、`core.autocrlf=false`），以及 `NODE_EXTRA_CA_CERTS`、`GIT_SSL_CAINFO`、`CURL_CA_BUNDLE`、`SSL_CERT_FILE`、`REQUESTS_CA_BUNDLE`——这些变量指向**包含常规根证书 + CF CA 的合并 bundle 路径** `/etc/ssl/certs/ca-certificates.crt`（CA 拷入系统库后它同时含两者；若某客户端只认单文件 CA 再单独给 CF CA 文件路径；不要只指向 CF 单 CA 文件导致普通未拦截站点证书反而不信）。非 pty 执行命令避免 `\r\n` 与 ANSI 控制码污染验收输出。

已知兼容风险如实标**未实测**：用 `rustls` + `webpki-roots` 自带根证书的 Rust 客户端可能忽略 OS 信任库与上述环境变量而握手失败（cargo 视编译后端可能是 libcurl+OpenSSL 或 rustls）。启动出站自检包含一次真实 HTTPS 拉包测试，失败即按 `env_selfcheck_failed` 处理（0 计费销毁）并报告；L4 实测若确认 `cargo` 不通则阻断对应包生态预设，不带病开放。

### 7.7 改规则与旧连接、R2 egress 准确口径与 100 MiB 上限

- **改规则不断旧连接**：官方含义是“open connections use the new handler without being dropped”——已建立 TCP 连接不被强制断开，新请求才走新 handler。已建立隧道可能继续传数据，所以**运行中收紧白名单或撤销联网权限不能只改拦截表**，必须走“停表 → drain 保存 WIP 与日志 → 销毁旧容器 → 用新白名单新建容器恢复新 attempt”（界面明示“收紧网络需要重建运行环境，已保存现场会自动带上，新规则只对新环境生效”），并记录 `allowlist_version` 变更事件。
- **R2 与 Containers egress 准确表述**（核对官方 `r2/pricing` 与 `containers/platform/pricing`，参考快照）：R2 自身**不收 egress 费**（`r2/pricing`：“There are no charges for egress for any storage class”，经 Workers API、S3 API、`r2.dev` 出网均免 R2 数据传出费）；但 **Containers 的出网流量收 egress 费**（`containers/platform/pricing`：“Egress from Containers is priced at the following rates”，北美/欧洲参考 $0.025/GB、每月含 1 TB；“Any egress to an R2 bucket is billed and priced at the above rates”——容器若经公网 S3 endpoint 往 R2 传数据，按 Containers egress 计费），且出站拦截 handler 单请求体上限 **100 MiB（104,857,600 字节）**，流式/multipart 也不绕过。
- 因此本设计让容器内日志与 WIP 经 `get_tcp_port` 受控 HTTP 通道分块（每块 4–8 MiB）交给 `CloudRun` DO，由 DO 用 **R2 binding**（`put`）写入**私有加密 R2 bucket**（绝不公开桶，复用 `BACKUPS` 加独立前缀或新桶，实装定）。目的与边界：不把 R2 长期 S3 密钥放进容器、规避单次公网请求 100 MiB 上限、可能减少容器公网 egress 字节；但**容器到 handler 的字节是否全部免计 Containers egress，官方定价页未逐项保证，标“未实测，以真实账号账单核对为准”**，不写死“走 binding 必然 0 egress”。下载一律走带鉴权的后端接口（每次请求校验归属），不暴露 R2 公网直链。

## 八、CPU/内存/磁盘/时长/并发上限与超时“先保留后销毁”

### 8.1 五类资源上限表

| 维度 | 配置与默认值口径 | 官方规格/上限参考快照（2026-12-26 查阅，默认配额可申请调高，真实账号未测） | 超限行为 | 是否计用户费用 |
| --- | --- | --- | --- | --- |
| CPU 与内存 | `durable_object` 策略在 `start({ instance })` 显式传 `instance`（不写 `wrangler.toml` 的 `instance_type`）；默认建议 `standard-2`（档位待拍板） | `lite` 1/16 vCPU / 256 MiB / 2 GB 盘；`basic` 1/4 / 1 GiB / 4 GB；`standard-1` 1/2 / 4 GiB / 8 GB；`standard-2` 1 / 6 GiB / 12 GB；`standard-3` 2 / 8 GiB / 16 GB；`standard-4` 4 / 12 GiB / 20 GB。单实例账号默认上限 8 vCPU / 24 GiB / 40 GB（可申请调高）；自定义对象 `{vcpu, memoryMib, diskMb}` 最小 0.0625 vCPU / 256 MiB / 2000 MB。容器**无 swap**，内存耗尽直接 OOM | OOM 杀实例；**绝不省略 `instance` 掉到默认 `lite`**（256 MiB/2 GB 跑 Rust/大构建极易 OOM 或 ENOSPC）；禁用 `dev`/`standard` 旧别名（官方两页说法不一） | OOM 属用户程序自身问题计入运行时长；实例默认档位成本待实测 |
| 磁盘 | 上限即所选实例磁盘容量；agent 监控工作区占用达规格 90%（建议阈值可配）暂停新写入命令并告警 | 见上表实例磁盘列；自定义最小 2000 MB | 写满 ENOSPC 时优先从 `.git` 对象/内存流式导出源码 diff/patch（不落临时大文件）保住源码改动；WIP 包大小上限截断并标 `truncated` | 按实际已运行秒数计 |
| 时长（三层分开） | ① 计费运行时长上限：只累计实际运行片，受免费池+预授权上限约束；② 单命令超时：`setsid` 独立进程组 + `timeout --kill-after` / `killpg`（建议宽限 5 秒可配）；③ 墙钟兜底 `hard_deadline_at` 与 `Ticket.expires_at` 对齐 | `setInactivityTimeout` 上限 6 小时，衡量的是 **DO 无请求空闲**而非容器 CPU 空闲，DO 重启即丢需重设——**禁止拿它当运行看门狗** | 计费到限未预授权 → 默认 `pause_and_ask`；单命令超时杀整个进程组；墙钟到点触发正常 drain+销毁 | 排队/审批/等用户/drain 不计；墙钟仅防悬挂 |
| 并发（三级信号量） | 单账号（组织）、单成员/空间、平台全局三级上限，均为持久租约信号量（数值待用户拍板） | CF `durable_object` 策略**不支持 `max_instances`**（官方 Wrangler 文档只接受 `default` 策略写 `instance_type`/`max_instances`）。平台全局天花板参照 **CF 账号级默认并发配额：Concurrent vCPU 15,000、Concurrent memory 60 TiB、Concurrent disk 300 TB**（默认限制可申请调高），**不是单实例 8 vCPU/24 GiB** | 超额进 `queued_capacity` 排队（不计费不扣免费池），超排队时限报 `concurrency_queue_timeout`（0 计费）；`Desk` active ≥12 预检即拒 `desk_active_limit`（与 `conversation.rs:420` 的 12 active 上限协同） | 排队一律 0 计费、0 免费池消耗 |
| 日志与上下文 | stdout/stderr 并发流式消费防管道死锁，等真实退出码；DO 内存只留 32–64 KB 环形预览缓冲 | DO isolate 内存上限 **128 MB**；单请求体 100 MiB 上限 | 完整日志按 4–8 MiB 分块经 R2 binding 写 R2；超单工单日志总量上限只留首尾并标 `log_truncated: true`；回模型单命令输出头尾截断合计 ≤32 KB | 日志采集不另计运行秒数 |

并发租约实现：持久化在协调 DO（或 D1 + 协调 DO 串行）带 TTL 与 DO alarm 心跳续约，防持有租约的 Worker/DO 崩溃后永久泄漏名额；获取租约与 `cloud_runs` 状态迁移在同一串行上下文原子完成，按预占规格的 vCPU/内存/磁盘扣减全局配额。

### 8.2 崩溃恢复与防重复执行

`start()` 同步返回不代表容器就绪（`running` 在 starting 阶段也是 `true`），对已运行容器再次 `start()` 会抛错。`CloudRun` DO 用 DO storage 持久 `container_started` 标记与 `/healthz` 握手（轮询 `get_tcp_port(port)` 请求 agent `/healthz` 直到成功或启动超时）判断就绪；启动超时判平台故障 0 计费并销毁。

所有有副作用命令下发前，先由 `CloudRun` DO 在 `state.storage()` 写 `{ job_id, step_seq, status: "dispatched" }` 并 **`await storage.sync()`** 再下发给 agent；agent 执行完把 `<job_id>.exit`（含退出码与结果哈希）写到容器内固定目录。DO 重启后在构造函数里若 `container.running()` 为 `true` 重新挂接 `monitor()`（`monitor()` 只保证 DO 15 分钟不被驱逐，且 DO 重启后旧 promise 丢失，须配 DO alarm 周期看门狗）并查询未完成 `job_id` 的 `.exit` 标记——已完成只收割结果，**绝不盲目重发命令导致 `git commit`、安装或删除跑两遍**。

### 8.3 统一收尾流水线（严格顺序，一条不能省）

适用于超时、用户取消、免费额度到点未预授权、管理员关功能与工单终态：

1. **先停用户计费表**：在 `CloudRun` DO 串行上下文记录 `billing_stopped_at`，结算并关闭当前 `running` 时间片写入 `cloud_runs`（整数毫秒累计），释放/结算预占（对接 #181）。**从这一刻起哪怕 drain 还要花 1 分钟，也绝不向用户计运行时长、不扣免费时长**。先写 `dispatch_state = 'stop_requested'` 与停止原因。
2. **停止新命令并吊销外部副作用能力**：通知 agent 停止派发新任务、杀正在运行的命令进程组；**在出站代理侧立即删除/吊销该 `run_id` 的凭据注入资格和推送授权**（并主动 revoke installation token）；关闭模型网关侧该 run 的调用权限。保证收尾期容器不能再 push 代码或外发数据。
3. **有界免费 drain 保存日志与未提交改动**（对用户 0 计费，设 drain 硬截止并受 DO alarm 强制约束）：
   - 上传完整日志（增量部分 + 尾部缓冲）到私有 R2；
   - 打包未提交改动与未推送 commit：已跟踪文件 `git diff HEAD --binary`（含 staged 与 unstaged；无 `HEAD` 的零 commit 仓库用文件清单 tar 归档）+ 未跟踪且未被 `.gitignore` 忽略的源码/文本（`git ls-files --others --exclude-standard -z` 枚举，正确处理中文/空格/换行文件名）；**0 commit 仓库不用 `git bundle`**（`git bundle` 要求 ≥1 commit），改用 tar 归档 + 逐文件 SHA-256 清单；
   - **敏感文件排除在平台/agent 受控代码里统一实现，不依赖各 OS 客户端自觉**（反例：Claude Code 的 Windows 原生客户端本地 bundle 排除规则曾漏掉 `.env`/`id_rsa`/`*.pem`）：默认排除 `.env`、`.env.*`、`*.pem`、`*.key`、`id_rsa*`、`id_ed25519*`、`.git-credentials`、`.netrc`、`.aws/`、`.config/gcloud/` 等；**打包时不解引用指向 `/etc`、`/proc` 或其他目录的符号链接**（防把容器/宿主秘密打进包）；同时排除构建产物与缓存目录（`target/`、`node_modules/`、`dist/`、`.venv/`、`__pycache__/` 等）——**源码 patch 永远优先于构建产物打包**，避免大 `target/` 把源码 diff 挤到截断线外。触发大小上限截断时记 `truncated: true` 与被排除清单，绝不谎称完整保留；
   - 信封加密（平台/用户数据密钥加密，密钥留在 DO/平台侧）写入**私有 R2**，元数据（对象 key、总字节数、SHA-256、`wip_expires_at` 到期时间、保留天数——建议 7 天标待拍板）写入 `cloud_runs`，到期由生命周期/定时任务删除并记删除审计。
   - 不默认把半成品推到远端 WIP 分支：那会改变用户 GitHub 仓库 refs 可见性；默认 R2 加密现场包，推 WIP 分支仅在用户勾选时作为可选项（拍板项 5）。
4. **优雅停机尝试 + 强制销毁**：先判 `container.running()` 并向 agent/容器主进程发 `signal(15)`（SIGTERM；官方 `signal` 要求容器 `running` 且信号参数 `1..=64`，容器已退出时调会抛错，须 catch），限时等短收尾窗口（建议 10 秒待实测调整）→ 调 **`destroy(Some("kiana-stop:<run_id>:<reason_code>"))`**（typed 签名 `destroy(Option<&str>)`，必须带固定可识别 reason 字符串，调用前先落 `expected_destroy_reason` 到 DO storage）。
5. **销毁确认与证据落库**：`await destroy(...)` 完成后，轮询确认 `container.running() == false` 并结合 `monitor()` 终态结算（区分我方 destroy reason 与异常退出，见第十章）与代理侧吊销记录，一次性把 `destroyed_at`（ms）、`destroy_reason`、`destroy_evidence`（销毁方式、running 复核、monitor 结果、token 吊销时间）、`wip_r2_key`/`wip_expires_at`/`workspace_saved` 写回 `cloud_runs`。同步 `Desk` 时：若 `Desk` 工单仍 active，喂一次 `Frame::TaskResult`（或超时已 `NeedsReview(expired)` 不篡改终态，仅把 late 信息记 `cloud_runs` 与 `late_result`）；若已 `Cancelled`，靠 `late_result` 至多记一次。
6. **drain 失败/超时与销毁兜底、UI 区分状态**：drain 超时或 R2 上传失败时，记录已上传分片与失败原因，**绝不无限等 drain 拖着不销毁烧钱**——到 drain 硬截止立即 `destroy()`，`workspace_saved` 如实记 `false` 或 `partial` 并展示“部分未提交改动未能完整保存”及原因；由 DO alarm 继续后台重试 token 吊销与 `destroy()` 确认。只有拿到销毁确认证据后才把 `cloud_runs.phase` 置为 `stopped_destroyed`，UI 才显示“环境已确认销毁（`destroyed_at`）”；在此之前 UI 显示“已取消、已停表（不再产生运行费用），环境清理中…”，超销毁 SLA（建议 60–120 秒目标值，待拍板）升级为 `cleanup_pending` 醒目告警并通知管理员/强制重试，**用户计费保持停止**。
7. **紧急安全例外**：若检测到容器内代码正尝试读取平台密钥或横向攻击等主动安全事件，允许**跳过 drain** 立即吊销凭据并 `destroy()`，记录中写明“因安全熔断未保存现场”。

**为什么暂停等审批/等用户不 `sleep` 或长挂容器**：CF 在容器醒着期间按 **provisioned（预配）** 内存和磁盘计费（不是按实际用了多少），挂着等 3 小时审批平台照样烧钱；而 `sleep` 又会重置默认根盘丢现场。因此“暂停并询问”默认两阶段：立即停用户计时表；若超过短宽限窗口（建议 60 秒可配，待拍板）仍未回复则 drain 后**销毁容器**，用户回复后新建 attempt 从 `base_commit_sha` + 已保存 WIP 包恢复现场（在 `wip_expires_at` 内有效）。既不烧平台驻留成本也不丢代码。

**“先保留日志和未提交改动”与 ADR-020 `:20` 的张力化解**：两者不矛盾——保留不等于塞进普通回执。日志和未提交改动保存在**私有加密 R2 短期过渡存储 + 用户自己的 GitHub 分支/PR**，通过**按 `task_id`/`run_id` 鉴权的独立云端详情接口**提供给派工本人查看/下载，不进 `Ticket.receipt`（6 键）、不进 `conversation` 普通消息、不广播给其他设备，到期自动删除并留证据。若用户在拍板项 1 不批准任何云端文件落地，则功能整体保持关闭，ADR-020 完全不受影响。

## 九、计费与防刷：对齐 #180、#277、#174 与 standing.md D06

### 9.1 两条独立费用线

- **模型 token 费**：照旧按 token 计，走平台模型网关的调用按 #180 模型价格表计费（BYOK——用户自带模型密钥——按 #174/#180 原则**不收平台模型 token 费**）。模型调用在容器外网关侧计量，容器内无法绕开网关偷跑 token。
- **云端运行环境时长费**：作为**非 token 独立计费项，按秒计量，绝不折算成 token**（落实 #180 第 8 条“云端执行环境的超时运行时间是单独的计价项，按秒计量，不折算成 token”与 #187 已拍板原则）。账单与用量页**单独列一行**“云端运行环境时长费”，明细含计费运行时长（秒，附毫秒累计说明）、超出单价、金额、价格版本号，与模型 token 费分行列示、分开小计。**没有超出免费时长的工单，运行费为 0（不产生运行费扣款流水，运行详情标“运行费 0（免费额度内）”）**（直接对齐 #187 验收第 5 条）。

### 9.2 计价精度与实施门禁

现状代码差距如实写明：`cloud/src/catalog.rs` 目前用 `f64` 价格和 `cost_micros`（微美元）求和 `.round()`，`model_quota_soft`（`cloud/migrations/0012_quota_windows.sql`）单位只有 `requests` 和 `cost_micros`，现网还有 `MODEL_REQUESTS_PER_DAY`（默认 100 次/天）按次限额（定位是防滥用限额而非计费）；余额账本/扣款（#181）与 Stripe 收款（#182）均未落地，`gateway.rs` 部分计量放在 `waitUntil` 后台任务（#180 指出客户端断开后最多再跑 30 秒可能丢计量）。

因此未来目标设计：金额用**整数纳美元（1e-9 USD）**存储与整数运算，不用浮点；每秒单价以整数纳美元表示；内部按 `duration_ms × nanos_per_second` 整数分子累计，**每张工单的运行时长费整单只舍入一次**到记账最小单位（不按每秒向上取整多扣）；价格表带 `price_version` 与生效时间，**上游成本价（Cloudflare 实际收取项）与对外售价（向用户收）分列**；派工受理（用户确认建单）时锁定 `price_version` 与免费时长/单价/阈值快照，之后改价不影响进行中工单与历史账单；**没有定价的实例档位/计价项不允许开放使用**（#180 原则）；平台自身的重试与切换上游不重复向用户收费；计费时间片事件同步持久化到 `cloud_run_events`/`cloud_runs`（不靠 `waitUntil` 裸奔记账，重放按事件 ID 幂等）。

**实施门禁（写死）**：#181 第一版余额账本（请求前预占、结束后结算）与 #182 收款未落地前，云端实装**只允许在免费额度池或管理员批准的内部预算内运行，超额一律默认暂停，不向用户产生任何超额应收款**。

### 9.3 三个时钟严格分开

1. **用户计费运行时钟（收费与扣免费池的唯一依据）**：由 `cloud_runs` 持久化计费时间片累加（每次进入/离开 `running` 写一条 `cloud_run_events` 区间 `{started_at_ms, ended_at_ms, billable_delta_ms, reason_code}`，`billing_stopped_at` 兜底）。
   - **计入**：容器内为交付物实际工作的执行阶段（含经用户确认的环境 setup/依赖安装与实际命令执行——setup 是否计入建议默认计入，并在确认卡明示“从环境准备好开始执行起计时，含你确认的依赖安装时间”；若用户希望 setup 也不计列入拍板项 7）。独立验证器复验建议由平台承担不计入（一并拍板确认）。
   - **不计入**：排队等并发信号量、预检、环境预检失败与启动失败等待；**等待审批**（`ApprovalRequest` 发出到收到决定/关闭/超时）、**等待用户回复**（`ask_user`/`waiting_user`/超预算暂停询问）；平台故障中断与自动恢复等待；停表后的 drain 保存现场与销毁清理。
   - **为什么绝不能拿 `Ticket.state == "running"` 计时**：`delivery.rs:69` 在收到 `ApprovalRequest` 时同样把 `Ticket.state` 设为 `Running`——审批等待期间 `Ticket.state` 就是 `running`，看它计时会把审批等待多扣给用户。必须用 `CloudRun` 自己的 phase 时间片切换打点。并行流规则：同一工单只要有至少一条活跃执行流在非等待状态推进就计一次时间（不因并行多开成倍多扣），全部进入等待才停表。
2. **用户墙钟总耗时**：从确认建单到终态的总时间，只用于展示和墙钟兜底 `hard_deadline_at`/`Ticket.expires_at`，不用于计费。
3. **Cloudflare 平台向 Kiana 收的平台成本（用于定价测算与对账，不等于向用户收的秒数）**：官方 `containers/platform/pricing`（页面修改 2026-12-07，2026-12-26 查阅，官方参考快照非 Kiana 售价、真实账号未测）：

   - 仅 **Workers Paid（$5/月）** 可用，Free 套餐不可用；按活跃运行每 **10ms** 计费，“Charges start when a request is sent to the container or when it is manually started. Charges stop after the container instance goes to sleep.”；**CPU 按 active 用量计，内存和磁盘按所选规格 provisioned（预配）量计**（原文：“Memory and disk usage are based on the provisioned resources... while CPU usage is based on active usage only.”）。月度包含赠送参考：25 GiB-hours 内存、375 vCPU-minutes CPU、200 GB-hours 磁盘；超出参考单价：内存 $0.0000025/GiB-s、CPU $0.000020/vCPU-s、磁盘 $0.00000007/GB-s。
   - 叠加成本项（防定价漏算亏损）：公网 egress（北美/欧洲参考 $0.025/GB 含 1 TB/月，区域不同价不同）、Durable Object 请求与时长、Worker 请求、Workers Logs/Observability（自 2026-12-01 起容器日志按 Observability 计费，FAQ 参考默认保留约 7 天）、R2 存储与操作次数、平台侧验证器/推送器计算成本，以及镜像拉取/冷启动/drain 耗时。
   - **成本差额承担**：用户等审批/等回复时我们对用户严格停表；若容器还在短宽限窗口里醒着，平台仍付 provisioned 内存/磁盘成本——这部分**由平台作为服务成本承担**，靠有界宽限窗口后自动 drain+销毁封顶亏损。计费证据因平台自身故障丢失时，宁可按可证明的较低区间向用户计或免单（保护用户不多扣），内部对上游成本对账标“费用未知/待核”而不谎报为 0（#180/#277 原则）。

### 9.4 免费时长配置、提醒与超额默认 `pause_and_ask`

所有面向 Kiana 用户的免费时长、单价、阈值数值一律 `待实测成本后由用户确定`，管理员可配置（给出配置键与单位）：

| 配置键 | 含义与单位 | 数值 |
| --- | --- | --- |
| `cloud_runtime_free_seconds_per_root_dispatch` | 每根派工任务共享的免费运行秒数 | `待实测成本后由用户确定` |
| `cloud_runtime_free_cycle_seconds_per_org` | 每组织每周期免费运行总秒数上限（周期选自然月 UTC 或账单周期，列拍板） | `待实测成本后由用户确定` |
| `cloud_runtime_overage_price_nanos_per_second` | 超出后每秒单价（内部整数纳美元/秒，管理界面同时显示美元/小时并注明整数换算与舍入方向；可按实例档位分价） | `待实测成本后由用户确定` |
| 提醒阈值与最大预授权超额上限 | 剩余比例/秒数阈值；预授权必须带最大超额秒数或最大金额上限 | `待实测成本后由用户确定` |

- **派工前展示与预授权**：确认卡显示本单可用免费时长、超出后单价、超额行为选择——默认【到免费额度后暂停并询问】（`pause_and_ask`），或【同意按已展示单价继续，最多到上限 X】（预授权必须有明确上限，绝不无限自动扣）。
- **快用完提醒**：到阈值推送 PM 通知/工单提醒（通知走 ADR-020 解耦的推送机制，推送失败不影响执行也不触发重跑），界面倒计时更新，并可给模型非打断的工具提示让它收尾保存。
- **到点默认暂停并询问**：免费时长耗尽且未预授权时立即停表进入等待用户区间，按有界宽限 drain 保存现场（不 sleep、不白挂容器），向用户发询问卡：【按展示的超出单价继续使用（需设上限）】或【结束并交回当前成果/下载现场包】。暂停期间 0 计费、不扣免费池。免费池为 0 时派工：预检直接提示“免费时长已用完”，要求用户显式勾选付费预授权上限才允许建单（且 #181/#182 未落地前直接拒绝付费超额）；**绝不起容器空跑再扣钱**。

### 9.5 平台故障重跑免费且不耗免费时长（只信平台证据）

判定**只信平台侧结构化证据**（CF API 错误码、容器 `monitor` 退出信号与 `exitCode`、DO/代理网关内部错误码、平台健康监控），**绝不采信仓库代码或模型在日志里打印的“platform error”字样**。

- **算平台故障（免单、已扣回补、不占免费时长）**：Cloudflare Containers 控制面 5xx/平台内部错误、宿主非预期维护回收中断（非用户进程自身 OOM）、Kiana 云端编排器（`CloudRun`/`Account` DO 非用户代码原因崩溃）、平台出站代理/控制通道自身故障、平台镜像损坏或平台侧验证器基础设施故障、本设计主动 `destroy` 之外的非预期平台终止。**排除误判**：我方主动 `destroy(Some("kiana-stop:..."))` 导致 `monitor` reject 是我方正常收尾（用户取消/超时销毁），不算平台故障，不触发免费重跑（靠 `expected_destroy_reason` 精确比对区分）。
- **不算平台故障（正常计免费池和时长）**：用户代码编译失败/测试失败/命令非零退出、用户程序自身死循环或内存泄漏 OOM（无 swap 被杀）、用户白名单没放行所需域名导致 403/连接失败（提示缺哪个域名帮排查但不免单）、GitHub 401/403/404（token 权限/仓库名/基线 commit 问题）、用户主动取消。
- **灰区（列拍板项 7）**：第三方基础设施故障（GitHub API/包源持续 5xx）是否免单——建议有平台侧记录的第三方 5xx 首次自动退避重试一次免环境运行费，持续不可用则暂停询问。
- **账务处理**：平台故障触发的重跑挂**同一个 `root_dispatch_id` 新建 `attempt`**，故障 attempt 标 `platform_fault = true`：① 故障 attempt 已耗运行秒数**不计用户账单，并把从免费池扣掉的毫秒数原样回补**（写幂等反向补偿事件，按事件 ID 幂等，重放 100 次只回补一次，对齐 #181 幂等结算）；② 重跑补偿 attempt 本身运行时长免运行费、不扣普通免费池，单独记 `platform_compensation_ms` 用于平台成本核算与封顶（建议每次故障最多补偿一次且**仅限本根派工任务**，防把补偿额度挪去跑无关仓库）。账单逐 attempt 列出“计费时长：0 秒（平台故障免单，原因码：…）”。

### 9.6 防拆单与防反复取消刷免费时长

1. **共享池而非按单发券**：免费时长从**根派工 `root_dispatch_id` 共享池 + 组织（账号）周期免费总池双重上限**按真实运行毫秒扣减（个人用户也是单成员组织，防换空间刷）。把一张大工单拆成 8 个子单（ADR-020 最多拆 8 条）或拆成 100 个独立工单、反复重跑新 attempt，扣的都是同一个组织周期池和根派工池——拆得再碎也领不到第二份免费时长。
2. **取消不退已耗、不重置池**：取消/重开不返还已实际运行秒数（已实时落账扣池），下一次重跑/续跑接着同一个池扣（跑 5 秒扣 5 秒，未进计费运行阶段取消扣 0 秒）。“快用完免费额度就取消重开领新的”在机制上无利可图。
3. **重跑共享 `root_dispatch_id`**：所有用户主动 `resume`/`rerun` 都挂同一 `root_dispatch_id` 扣同一个池；UI“从头重跑”只重置代码到 `base_commit_sha`，**绝不重置免费额度账本**（平台故障补偿是唯一的免扣例外，且单独记账封顶）。
4. **D1 持久幂等键突破 `seen` 128 窗口**：预检确认建单、`cancel`、`resume`、`budget-decision` 等改变配额与费用的接口在 D1 用 `idempotency_key + account_id` 唯一索引持久去重，不依赖 `Desk.seen` 的 128 条滚动窗口（`store.rs:29`）；扣减免费池与写时间片在同一事务/DO 串行写内原子完成。
5. **启动频率与行为限流（对齐 #189 防滥用方向）**：对同一组织每分钟/每小时新建容器次数、极短间隔连续取消重跑次数、同一 `(repo_id, base_commit_sha, objective_hash)` 高频重复运行设可配阈值，触发时限流排队或要求人工确认。**不收“最低 5 分钟起步扣费”**（按实际运行秒计，避免误伤正常短任务；防刷靠共享池+限流）。
6. 自托管按 #174 原则可关闭全部计费功能（关闭时免费池/运行费账本限制一并停用）。

### 9.7 与 `standing.md` D06 的关系

原样引用当前 `docs/wiki/decisions/standing.md:14` D06 原文：“**云端按 token 用量计费，不按次数**”（出处 `#174、#180`）。

三条已核实上下文：① #174 正文“先定下来的原则/目标第 2 条”已写明“按 token 用量计费……**唯一的例外是可选的云端执行环境，每张工单送一段免费运行时间，超出部分单独列一行，见 #187**”（epic 层面已给 #187 留非 token 例外口子）；② #180 第 8 条写明“云端执行环境的超时运行时间是单独的计价项，按秒计量，不折算成 token”；③ #277 用户 2026-12-25T13:38:29Z 评论批准了 D06 的另一个例外（模型内置联网搜索等上游按次收费工具按“实际次数 × 目录单价”单列，并明确**由 #277 的实现 PR 去改 `standing.md` D06**——当前 `standing.md:14` 原文还没改）。

结论：按运行时长（秒）收费属于资源用量计费而非“按工单次数收门票费”，但与 D06 字面上“按 token 用量计费”存在字面张力。本 PR **绝不修改 `standing.md`**（`standing.md:20` 规定新决定只在用户明确说了以后才加），把 D06 文字同步修订列入拍板项 4，由用户批准后的未来实装 PR 去改 `standing.md`（若 #277 先合入改了 D06 行，未来 PR 在其新文本基础上追加运行时长例外，处理冲突不覆盖 #277 例外）。

## 十、Cloudflare / Wrangler 4.176.0 / worker = "=0.8.7" 平台事实与工程适配

统一验证状态声明：本章事实来自本机**非编译仓库代码**方式的核实（Wrangler 4.176.0 `unstable_readConfig` 与 `wrangler deploy --dry-run`/`wrangler dev --local` 局部验证、官方文档原文、本地 cargo registry 与 workerd 源码阅读），或源码静态阅读。**凡涉及 Rust 侧 `js_sys::Reflect`/`extern` 调用的代码写法一律未编译确认，完整 Worker 集成未编译，也未在真实 Cloudflare 账号实测**；未来实装第一步必须先做最小技术验证 spike。`cloud/Cargo.toml` 当前 `worker = { version = "=0.8.7", features = ["d1"] }` 固定不动，本设计**不要求升级 `worker` 大版本**（已核对本地缓存 `worker-0.9.0/src/container.rs` 与 `0.8.7` 相同，单纯升 0.9.0 也补不上 `exec`/`interceptOutbound*` typed 封装；若未来要改依赖须单独审批并改 `Cargo.lock`）。wasm 侧遵守 `LocalSet`/`!Send` 边界，可取消调用传 `CancellationToken`，存盘 JSON 只用 `kiana-json`。

### 10.1 Wrangler 4.176.0 配置路线（`cloud/wrangler.toml` 未来改法，本 PR 不改）

- 当前文件有 `[[migrations]] tag="v1" new_sqlite_classes=["Account"]`，无 `exports`。用本机 Wrangler **4.176.0** `unstable_readConfig` 实测：`migrations` 与 `exports` **互斥**，同时出现直接报错 `` `migrations` and `exports` are mutually exclusive ``。因此官方示例的 `[exports.CloudRun]` **不能**直接和现有 `[[migrations]]` 一起加。
- 选定配置路线（已实测 `unstable_readConfig` 解析通过）：
  - 保留原 `[[migrations]] tag="v1"` 不动，新增 `[[migrations]] tag = "v2" new_sqlite_classes = ["CloudRun"]`（tag 名实装时确认不冲突）；
  - 新增 `[[durable_objects.bindings]] name = "CLOUD_RUNS" class_name = "CloudRun"`；
  - 新增 `[[containers]]`：写 `name = "kiana-cloud-run"`、`class_name = "CloudRun"`、`scheduling_policy = "durable_object"` 与 `[containers.images.base]`；**绝不写 `instance_type`、`max_instances` 或顶层 `image`**（官方 Wrangler 文档明确 `durable_object` 策略拒绝 `instance_type`/`max_instances`）；
  - `[containers.images.base]` 推荐写预构建 digest `image = "<account-id>/<repo>@sha256:<digest>"`（Wrangler 4.176.0 `config-schema.json` 的 `DurableObjectContainerImage` 支持 `image` 字段，digest 不带 registry host 的 `<account-id>/<repository>@sha256:...` 形式以实装验证为准）。
  - **已实测复现的坑**：若写 `dockerfile = "./container/Dockerfile"`，Wrangler 4.176.0 在 `wrangler deploy --dry-run`（`npm run build`）阶段就要求本地 Docker CLI/daemon 可启动，Docker daemon 不在运行时实测报错 “The Docker CLI is needed to build the configured image before deploying (even in dry-run mode)”。而 `cloud/test/fixture.mjs`（:93-94 一带）与 `cloud/scripts/deploy.mjs`（:66 一带）目前只删 `[build]` 段、不会剥 `[[containers]]`，会导致无 Docker 环境的现有云端集成测试和构建全红。因此选 digest `image` 预构建路线（镜像构建推送放独立 CI job）；若未来改回 `dockerfile`，必须同步改 `fixture.mjs`（用其已有的 `mapRuntimeConfig` 钩子）与 `deploy.mjs` 在无 Docker 模式下剥离容器配置。

### 10.2 `worker 0.8.7` typed API 清单与原始 JS 调用

`worker::durable::State::container()`（`durable.rs:281-283`）返回 `Option<worker::Container>`；`state.as_raw()`（`durable.rs:287-289`）返回 `&worker_sys::DurableObjectState`（底层 JS `DurableObjectState`）。typed `worker::Container`（`container.rs:13-43`）**只有**：

- `running() -> bool`；
- `start(Option<ContainerStartupOptions>) -> Result<()>`（**同步非 async**；workerd `Container::start` 也是同步 `void` 返回，立即返回不代表就绪）；
- `wait_for_exit()`（内部 `JsFuture::from(self.inner.monitor()).await?` 返回 `Result<()>`，丢掉 resolve 值与原始 exitCode/reason）；
- `destroy(Option<&str>)`（**必须传 `Option<&str>` 参数，不能无参调**）；
- `signal(i32)`；
- `get_tcp_port(u16) -> Result<Fetcher>`（**同步返回 `Result<Fetcher>`**，`container.rs:37` 无 `async`）。

**没有** typed `images`、`exec`、`interceptOutboundHttp/Https`、`interceptAllOutboundHttp`、`inspect`、`snapshotContainer`。

`ContainerStartupOptions` 陷阱：`worker-0.8.7/src/container.rs:116-129` `impl From<ContainerStartupOptions> for Object` 会把非空 `entrypoint`、`Some(enableInternet)`、非空 `env` 用 `Reflect::delete_property` **删掉**（本地源码核对所见，**未编译复现**）。因此不用 `ContainerStartupOptions`、不调 `Container::start`（它只收该类型并调有问题的 `.into()`）、绝不 `start(None)`（`durable_object` 策略下 `options` 与 `image` 必填，缺 `image` 时 `monitor` reject，缺 `instance` 默认掉到 `lite`）。

正确的原始调用方式（用 `#[wasm_bindgen] extern "C"` 声明，`this` 取 `container.as_ref()`——`worker::Container` 实现 `AsRef<JsValue>`，`container.rs:58`）：

- `start`：声明 `#[wasm_bindgen(method, catch, js_name = start)] fn raw_start(this: &JsValue, options: &JsValue) -> Result<(), JsValue>;`。`options` 用 `js_sys::Object::new()` + `Reflect::set` 手工构造：`"image"`（字符串——先从 `Reflect::get(container.as_ref(), &JsValue::from_str("images"))` 拿 `images` 对象再 `Reflect::get(&images, &JsValue::from_str("base"))` 读出 digest 引用字符串并断言非空，读取失败回退服务端配置的受信 digest 常量）、`"instance"`（如 `"standard-2"` 或 camelCase 对象 `{ vcpu, memoryMib, diskMb }`）、`"enableInternet"`（`JsValue::from_bool(false)`），可选 `"entrypoint"` 与只含非敏感变量的 `"env"`（绝不放凭据）。同步返回后进入 `/healthz` 握手 + 挂接 `monitor`。
- 出站拦截：`this` 同样取 **`container.as_ref()`（JS Container 实例）**，**不是 `state.as_raw()`**（`DurableObjectState` 上没有 `intercept*` 方法，绑错会 TypeError）。返回值都是 `js_sys::Promise`，用 `JsFuture::from(promise).await` **逐个 await**：
  - `interceptAllOutboundHttp(this: &JsValue, binding: &JsValue) -> js_sys::Promise`（JS 侧只有 `binding` **1 个参数**，extern 连 `this` 共 2 个参数）；
  - `interceptOutboundHttps(this: &JsValue, addr: &str, binding: &JsValue) -> js_sys::Promise`（JS 侧 2 个参数 `addr`、`binding`；本方案不用 `interceptOutboundHttp`）。
  - `binding` 参数传 `worker::Fetcher`（实现 `AsRef<JsValue>`，传 `fetcher.as_ref()`）。所有 extern 集中在单个小模块（如 `cloud/src/service/relay/cloud_container_raw.rs`），全部标“未编译确认，实装第一步编译与 spike 验证”。不使用不存在的 `getRaw` 命名。

### 10.3 出站 handler 闭环：薄 `cloud/entry.js` + loopback `props`

为什么不能把 `ctx.exports.default` 传给 `interceptOutboundHttps`：当前默认导出是 `worker-build` 生成的 `Entrypoint`（Proxy），其 `fetch` 指向 `cloud/src/service.rs` 的 Kiana API `router`——只匹配 `/api/health`、`/api/pm` 等内部 API，对 `https://github.com/...` 返回 404/401，不做上游代理转发。

为什么不用 Rust 宏或 `worker-build 0.8.7` 直接产出 `extends WorkerEntrypoint` 的命名导出：`worker-0.8.7`/`worker-macros-0.8.7` 没有 `WorkerEntrypoint` 过程宏或 `ctx.exports` 封装；`#[event(fetch)]` 宏（`worker-macros-0.8.7/src/event.rs`）把函数名硬编码为 `fetch`。核对 `worker-build-0.8.7/src/js/shim.js` 与 `src/main.rs`：`generate_handlers` 把非系统导出函数挂到 `Entrypoint.prototype` 只输出 `export default new Proxy(Entrypoint, ...)`；`add_export_wrappers` 为 `export class` 生成包装，而 `#[durable_object]` 类是 DO 类；从 Rust `#[wasm_bindgen] pub struct` 导出普通 JS 类**不是 `extends WorkerEntrypoint`**，workerd 不按 WorkerEntrypoint 处理。

选定方案：**手写薄受控 `cloud/entry.js`**（约 50 行，版本控制），`wrangler.toml` 的 `main` 改为 `"entry.js"`（`[build] command` 保持 `worker-build --release --locked` 输出 `build/`）：

```js
import { WorkerEntrypoint } from "cloudflare:workers";
export { default } from "./build/index.js";
export { Account } from "./build/index.js";
export { CloudRun } from "./build/index.js"; // 与未来 #[durable_object] 类名一致

export class CloudGitReadProxy extends WorkerEntrypoint {
  async fetch(request) {
    const props = this.ctx.props ?? {};
    // props 只含 run_id / account_id / binding_role 与白名单快照版本；不放长期明文 token
    // 按角色做固定 ACL：校验 run_id 有效 → 解析授权 repo → 校验 path → 查服务端 token 覆写 Authorization → redirect: "manual"
    return new Response("not implemented in this design document", { status: 501 });
  }
}
// 同理导出 CloudAllowlistProxy、CloudDenyProxy（均 extends WorkerEntrypoint，各角色固定 ACL）
```

**安全细节**：`props` 在 Workers 运行时是持久可序列化对象，**不把长期密钥放进 `props`**——`props` 只放 `run_id`/`account_id`/`binding_role`（如 `"github_ro"`、`"allowlisted_https"`、`"deny_all"`）与白名单版本快照，真 token 由 handler 内按 `run_id` 从服务端内存缓存或加密存储查询。推荐**按角色分 handler 类**（`CloudGitReadProxy`、`CloudAllowlistProxy`、`CloudDenyProxy`），`props` 只传 `{ run_id }` 等最小字段，避免通用代理被 `props` 参数滥用。

从 DO 里拿 loopback `Fetcher` 的 Rust 写法（**JS loopback + `props` 已在本机 `wrangler dev --local` 实测通过；Rust 类型转换未编译确认**）：用 `wasm_bindgen::JsCast::unchecked_ref::<JsValue>(self.state.as_raw())` 拿到 `state.as_raw()` 的 `&JsValue`，`Reflect::get(state_js, &JsValue::from_str("exports"))` 拿 `ctx.exports`；`Reflect::get(&exports, &JsValue::from_str("CloudGitReadProxy"))` 拿工厂函数并 `dyn_into::<js_sys::Function>()`；构造 `init` 对象 `Reflect::set(&init, &"props".into(), &props_obj)?`，调 `f.call1(&JsValue::UNDEFINED, &init)?`（`ctx.exports.<Class>({props})` 是普通函数调用，用 `Function::call1`）；返回值经 `unchecked_into::<worker_sys::Fetcher>()` 并用 `worker::Fetcher::from(...)`（`worker-0.8.7/src/fetcher.rs:121` 有 `impl From<worker_sys::Fetcher> for Fetcher`）得到 `Fetcher`，再传 `.as_ref()` 给 `interceptOutbound*`。

实测记录如实标注：已在本机临时目录用 Wrangler 4.176.0 `wrangler dev --local` 实测 DO 内 `this.ctx.exports.EgressProxy({ props: { account: "acc-1", run: "run-9" } })` 返回可调用的 `Fetcher` 且 `this.ctx.props` 原样到达 handler（临时目录已清理）；另实测 `main = "entry.js"` + `export { default, Account } from "./build/index.js"` + `export class ... extends WorkerEntrypoint` 通过 `wrangler deploy --dry-run` 打包（`entry.js` 由 Wrangler esbuild 连同 `./build/index.js` 与 wasm 打包，而 `worker-build` 仍只产 `build/`）。上述 Rust `js_sys` 转换代码本身未编译确认。

### 10.4 `monitor` / `destroy` 真实行为与平台陷阱对策表

`monitor()` 与 `destroy()` 行为已核对 `workerd` `container.c++:960-1010`（源码阅读事实，真实账号未测）：

- `monitor()`：未运行时调用抛 `Error("monitor() cannot be called on a container that is not running.")`；退出码 0 且无 destroyReason 时 **resolve `undefined`**（没有数字退出码）；非零退出 **reject 带 `.exitCode` 属性的 JS `Error`**；`destroy(reason)` 使挂起的 `monitor()` 以传入的 `reason` 值 **reject**。typed `wait_for_exit()` 会吞 resolve 值并统一包装错误，因此本设计用最小 extern 直接 `JsFuture::from(raw_monitor_promise)` 保留原始 JS reject 值：先在 DO storage 落 `expected_destroy_reason = "kiana-stop:<run_id>:<reason_code>"` 再调 `destroy(Some(&same_string))`；`monitor` reject 值等于 `expected_destroy_reason` 判为**我方主动销毁**（绝不触发平台故障免单或自动重跑），resolve `undefined` 按退出码 0 处理。DO 重启重挂 `monitor` 并用 DO alarm 做周期看门狗。
- `destroy(error)`：`workerd` 中若 `!getRunning()` 直接 `return js.resolvedPromise()`（不发 destroy RPC，仅 cancelStart）；运行时调 `destroy` 同时等 destroy RPC 与 `monitor->stopped` 才 resolve。所以容器早已 OOM/崩溃时 `destroy` resolve 只是幂等返回——销毁证据必须组合：`destroy()` 完成时间 + `container.running() == false` 复核 + `monitor` 终态记录 + 代理侧凭据吊销记录，一起写 `destroy_evidence`。

| 平台陷阱（官方参考/源码阅读，真实账号未测） | 本设计对策 |
| --- | --- |
| 仅 Workers Paid（$5/月）可用 Containers，Free N/A | 拍板项 2 决定付费套餐与 spike 预算 |
| 10ms 计费粒度；CPU active、内存磁盘 provisioned；sleep 才停平台计费 | 用户停表即 drain 销毁；宽限窗口平台承担并封顶 |
| `lite` 默认 256 MiB/2 GB 易 OOM/ENOSPC、无 swap；`dev`/`standard` 别名不一致 | 显式传 `instance`（建议 `standard-2` 待拍板），禁别名 |
| `start()` 同步返回、`starting` 时 `running` 已为 true、运行中再 `start()` 抛错 | `container_started` 持久标记 + `/healthz` 轮询握手 |
| `setInactivityTimeout` 最大 6h、测 DO 空闲、重启丢失 | 不作看门狗，用 DO alarm + 自己的时间片 |
| `get_tcp_port` 在端口未监听/未就绪时请求失败；其字节是否计 Containers egress 未实测 | `/healthz` 轮询重试与超时；字节计费列 L4 成本核对项 |
| 命名镜像参考上限 100 个/账号 50 GB、单镜像不超实例盘；删仍被旧 Worker 引用的镜像会导致回滚失败；运行中容器不随 Worker rollout 重启 | 镜像 digest 不可变、旧镜像保留一个回滚窗口再清理、回滚前排空销毁所有云容器（见第十二章） |

## 十一、用户界面、交互体验与错误规格表

### 11.1 6 条体验承诺

1. 不开就不碰文件：没开开关时，哪怕主 PM 账本在云端（`pm.location = cloud`），项目文件也留在你自己的电脑上。
2. 选哪就在哪跑，绝不偷换：默认选“在我的电脑上”，只有你逐单明确选了“在云端临时环境运行”并确认才上云；电脑掉线也不会悄悄改派到云上。
3. 开始前看清花多少：确认卡直接写明本单免费时长、超出单价、超额默认暂停还是继续，预检没过不建容器、不计费。
4. 等待不烧秒表：排队、等你批准、等你回复的时间一律不计运行费、不扣免费时长。
5. 取消马上停表，现场有交代：点取消立刻停止计费，并在环境销毁前尽力保存日志和未提交改动给你下载；“已停表”与“环境已确认销毁”分开显示，绝不假装已销毁。
6. 验收不过绝不冒充完成：云端结果和本机用同一套验收代码与独立复验，证据不足或需人工就留给你复核（`needs_review`），绝不把跑了一半的活标成“已验收”。

### 11.2 入口、`pm-cards.js` 兼容与新旧 API 边界

- **入口单选**：派工页（`cloud/web/pm.js` 与 `cloud/web/pm-cards.js`）确认卡把执行位置做成两组明确单选：**【在我的电脑上（选择已登记设备）】**（默认，沿用 `view.devices` 下拉）与 **【在云端临时环境运行】**。云端单选组只在鉴权接口 `GET /api/pm/cloud-capabilities` 返回该组织已开启且账号可用时可选；不可用时显示原因或置灰（区分“组织开关未开/未批预算”与“免费额度已用完”）。云端目标**绝不塞进 `view.devices`**。公开部署级接口 `/api/capabilities` **保持不变**（其契约声明 “No account data”，不往里塞账号配额或开关）。
- **`pm-cards.js` 细节**：`renderCards`/`choices` 按钮在 `cloud/web/pm-cards.js`（`:71-76` 遍历 `task.choices` 渲染“派给 …”按钮），`contract` 用 `view.devices.find(d => d.id === task.device)` 找设备名、找不到时回退显示原始字符串 `task.device`（`pm-cards.js:33`）。因为云工单 `task.device` 是 `"cloud-ephemeral"` 且不在 `view.devices` 里，旧版网页会把 device 显示成原始字符串 `cloud-ephemeral`，且 `Desk::snapshot` 不会给 `device.is_some()` 的单附 `choices`（服务端再在 `pm_request` 拦截对云单的 `Choose` 双保险）。新客户端在 `pm-cards.js`/`contract` 识别 `CLOUD_TARGET_ID` 显示中文名“云端临时环境”，加显示守卫隐藏云卡上的本机选择按钮；`pm.js:273-281` 设备下拉只遍历 `view.devices.filter(d=>d.online)`，天然不混云端目标。文案用现有 `pmText(zh, en)` 双语函数。
- **旧客户端表现**：`/api/pm` 快照里的云单就是标准 `Ticket`（6 态 `state`、6 键 `receipt`、无新增字段，`device = "cloud-ephemeral"`）。旧客户端**不崩、不劫持改派、不把云单重派本机**：能看到进度和审批卡，能批准/拒绝（`Decide` 已对云目标放开 socket 检查）和取消；看不到分支/PR 链接与费用明细（只显示 `receipt` 汇总），卡片提示一句“云端运行详情请在网页新版查看”（写进 `conversation` 的消息不含源码文件内容，符合 ADR-020）。
- **首期客户端范围**：首期**只开放浏览器同源会话**发起云端派工、预检、取消和查看详情——对这些路径调 `console_data::authorize(req, user, origin)?`（限定 `user.browser()`，注意普通 `/api/pm` 精确匹配不放行 `/api/pm/cloud-runs` 子路径，且 `service.rs:148` 前须过 `capabilities.rs` `authorized_path`）。CLI `kiana work pm` 与设备会话（CSRF 面与自托管 `pm.location` 分歧）首期不改、不放行云端写接口（CLI 能否只读查看列后续扩展）。

### 11.3 全部新 HTTP 接口（URL + 方法表）

未来实装时必须把下表所有路径加进 `cloud/src/service/capabilities.rs` 的 `authorized_path`（精确路径 + 受控前缀 `/api/pm/cloud-runs/`），否则在路由前直接 404：

| 方法 | URL | 用途与鉴权 | 是否写 `Desk.tickets` / 起容器 |
| --- | --- | --- | --- |
| GET | `/api/pm/cloud-capabilities` | 返回组织开关、预算状态、可用规格、剩余免费额度与定价版本（浏览器同源鉴权 `console_data::authorize`） | 否 / 否 |
| POST | `/api/pm/cloud-runs/preflight` | 执行 0 成本预检（8 项清单），写 `cloud_run_preflights`（TTL 10 分钟）返回 `preflight_id` | 否 / 否 |
| POST | `/api/pm/cloud-runs` | 带 `preflight_id` + `idempotency_key` 确认建云单（锁内建 `Ticket` + `cloud_runs`） | 是（`device=CLOUD_TARGET_ID`）/ 触发排队启动 |
| GET | `/api/pm/cloud-runs` | 列出当前用户可见的云运行摘要（按 `root_dispatch_id` 聚合 attempt） | 否 / 否 |
| GET | `/api/pm/cloud-runs/{id}` | 云端详情：phase、计费区间与秒数、`checkResults`、分支、PR URL、`destroyed_at`/`destroy_evidence`、错误码（`{id}` 为 `run_id` 或 `task_id`） | 否 / 否 |
| POST | `/api/pm/cloud-runs/{id}/cancel` | 幂等取消：先写 `stop_requested` + `billing_stopped_at` 停表，再 drain 销毁 | 更新对应 `Ticket` 状态 / 销毁环境 |
| POST | `/api/pm/cloud-runs/{id}/resume` | 基于保存的 WIP 现场续跑（新 `attempt`、新 `task_id`、新 `Ticket`，同 `root_dispatch_id`） | 新建 1 张 `Ticket` / 起新容器 |
| POST | `/api/pm/cloud-runs/{id}/rerun` | 按原配置从 `base_commit_sha` 重跑（新 `attempt`、新 `task_id`；平台故障免单也走此端点带 `reason`） | 新建 1 张 `Ticket` / 起新容器 |
| POST | `/api/pm/cloud-runs/{id}/budget-decision` | 免费额度耗尽后的用户决定（设上限继续 / 结束保存现场），幂等键去重 | 更新运行状态 / 按决定销毁或恢复 |
| POST | `/api/pm/cloud-runs/{id}/retry-push` | 仅重试推送分支（不推则按已导出包重推，不重跑容器） | 否 / 否 |
| POST | `/api/pm/cloud-runs/{id}/retry-pr` | 仅幂等重试创建/关联 Draft PR（不重跑容器） | 否 / 否 |
| GET | `/api/pm/cloud-runs/{id}/wip-download` | 鉴权下载私有 R2 WIP/patch 包（每次请求校验归属与 `wip_expires_at`，防 IDOR，不返公网直链） | 否 / 否 |
| GET | `/api/pm/cloud-runs/{id}/logs` | 分页/有界读取日志（服务端二次脱敏已知 token 模式兜底，校验归属） | 否 / 否 |

浏览器现有 `POST /api/pm` 里的 `Action::Decide`/`Cancel` 也沿用（`Decide` 服务端放开云目标 socket 检查，`Cancel` 被服务端拦截转发到同一幂等取消函数）；`Account` DO 内部 `POST /pm/cloud-event` 仅供本脚本内部 loopback 调用，不经公网 `authorized_path` 暴露给用户。

### 11.4 0 成本派工前预检 8 项清单

全部在起容器前完成；预检失败不建 `Ticket`、不占 12 active 名额、不扣免费时长、0 计费：

1. 平台管理员总开关与组织功能开关开启、当前成员有云端派工权限（预算操作权限）；
2. 项目别名过 `valid_alias`（1–40 ASCII）且已在服务端绑定唯一授权 GitHub `repo_id` 与允许基准分支；用平台 GitHub App token 调 REST 预检：区分 404（仓库不存在或未授权给 App）与 403（权限不足/SAML SSO 未授权/组织 IP allowlist 限制）。说明 CF 容器默认**无固定独享出口 IP**，开启严格固定 IP 白名单的 GitHub 仓库**暂不支持**云端运行，明确提示改用本机；
3. `base_branch` 与解析出的 `base_commit_sha` 在远端真实存在（`GET /repos/{owner}/{repo}/commits/{sha}` 验证），不存在直接报 `base_commit_missing` 拒绝，**绝不回退默认分支**；若交回分支/Draft PR 则一并检查平台侧 App 的 `contents: write`/`pull_requests: write` 授权（若用户已拍板平台写权限）；SAML SSO 要求时给授权引导链接；
4. 验收条件 1..=8 条，每条过 `text_ok(c, 512)`（UTF-8 **字节** ≤512，无除 `\n`/`\t` 外控制字符，Windows `\r\n` 先归一成 `\n`）且 `objective` ≤4096 字节（`lib.rs:75-90`），每条解析为 7 族可判定检查（拒绝或要求改写 `Undecidable`，提示中文文件名对 `default_check` 切词不可靠）；UI 输入框实时显示 UTF-8 **字节数**（512 字节约 170 个汉字）；
5. 网络白名单合并预览：总数 ≤50 个域名（预算 104 ≤128 entries）、不含内网/元数据 IP、不含模型 API 域名、不含 `denied_domains`；
6. 实例规格合法且在账号允许范围内、当前并发队列状态（满则告知进入排队，排队 0 计费）；`Desk` 当前 active 工单数 <12（`new_ticket` 上限预检预留核对）；
7. 免费额度与价格版本快照展示：剩余免费秒数、超出单价、默认超额动作；免费池为 0 时要求显式付费预授权（#181/#182 未落地前直接拒绝付费超额并说明）；
8. 预检通过写 D1 `cloud_run_preflights`（TTL 10 分钟）返回 `preflight_id` 与确认卡渲染数据，**不建 `Ticket`、不起容器**。

### 11.5 典型场景对照表

| 场景 | 执行位置与路由 | 是否起云端容器 | 运行时长计费 | 结果交回与现场 | 关键保证 |
| --- | --- | --- | --- | --- | --- |
| 默认关闭（组织开关 false）用户普通派工 | 本机 `routing` 选登记设备 | 否 | 无云运行费 | 本机原流程回执 | 预检/建云单 API 返回 `cloud_disabled`，即使 `pm.location=cloud` 代码也不出本机 |
| 本机全部离线，用户未显式选云端 | `queued`/`choose_device`/`no_eligible_device` 等用户 | 否 | 0 | 留在本机队列 | 云目标不在 `pm_devices`/`view.devices`，绝不自动切云端 |
| 本机繁忙、模型提案建议云端、`autoRead` 开启 | 本机确认或排队；模型提案待确认 | 否 | 0 | 本机流程 | `autoRead` 只限本机只读；模型建议不能触发云端 |
| 用户选云端但预检未过（SHA 不存在/白名单超限） | 预检拦截，只写预检记录或即时拒绝 | 否 | 0 | 无现场 | 不占 12 active 名额，不进 `Desk.tickets` |
| 预检通过，用户关掉页面放弃确认 | 无建单 | 否 | 0 | 预检记录 10 分钟 TTL 过期清理 | 快照里无可被旧客户端 `Choose` 劫持的单 |
| 云端排队等信号量 / 等用户审批 | `cloud_runs` phase `queued_capacity`/`waiting_approval` | 已建或排队（等待审批时按宽限策略处理） | 排队/审批期间 0 计费（审批时 `Ticket.state` 虽为 Running 也不计） | 时间线记录区间 | 用 `cloud_runs` 时间片而非 `Ticket.state` 计时 |
| 免费时长耗尽且用户未预授权超额 | `pause_and_ask` → 有界宽限后 drain+销毁 | 宽限后销毁 | 耗尽即停表，超额 0 应收 | WIP/日志加密存私有 R2（带 TTL） | 不产生超额账单；用户回复后新 attempt 恢复 |
| 平台故障（如容器控制面 5xx、非预期宿主回收） | 同 `root_dispatch_id` 新 `attempt` 免费重跑 | 销毁旧的重起新的 | 故障 attempt 0 计费并幂等回补误扣免费池；补偿 attempt 不计普通免费池 | 从基线/已存现场重跑 | 排除我方 `kiana-stop:` destroy reason；只信平台证据 |
| 交付零 diff | 正常走独立验收 | 已运行后销毁 | 按实际运行秒数计（免费池内为 0） | 不推空分支、不开空 PR，显示“未产生代码改动”+验收结论 | 验收结果仍如实给 |
| push 成功但建 Draft PR 失败 | 容器已销毁，平台侧重试建 PR | 不重跑容器 | 重试建 PR 0 运行费 | 远端分支已在，给分支链接与重试按钮 | 幂等查已有 `head` PR，不重复建 |

### 11.6 错误规格表

| 错误码 | 中文用户文案（含变量） | 费用处理 | 现场去向 | 可点按钮 |
| --- | --- | --- | --- | --- |
| `cloud_disabled` | 云端临时执行环境未开启。你的电脑和本机派工不受影响。 | 0 计费，未建容器 | 未创建 | 【在我的电脑上运行】【了解如何开启】 |
| `cloud_plan_not_approved` | 管理员还没有批准云端付费套餐与容器预算，暂不能使用云端运行。 | 0 | 未创建 | 【在我的电脑上运行】【联系管理员】 |
| `cloud_forbidden_member` | 当前账号成员没有云端派工权限（需要操作组织预算）。 | 0 | 未创建 | 【改在我的电脑上运行】【申请权限】 |
| `repo_unbound` | 项目 `{project}` 还没有绑定授权的 GitHub 仓库。 | 0 | 未创建 | 【绑定仓库】【改在我的电脑上运行】 |
| `repo_not_found` | 找不到仓库 `{repo}`，或它还没有授权给 Kiana GitHub App。 | 0 | 未创建 | 【去 GitHub 授权 App】【重新预检】 |
| `repo_access_denied` | 访问 `{repo}` 被权限或组织安全策略拒绝：`{detail}`（如 SSO 未授权；云端无固定出口 IP 时不支持 IP 白名单仓库）。 | 0 | 未创建 | 【去 GitHub 完成授权】【改用本机执行】 |
| `base_commit_missing` | 基准提交 `{commit}` 在远端 `{base_branch}` 上不存在（可能只在本地未推送）。不会自动改用默认分支。 | 0 | 未创建 | 【去推送本地提交】【改用分支最新提交】 |
| `invalid_project_alias` | 项目别名 `{project}` 不符合命名规则（需 1–40 位 ASCII 字母数字、`_` 或 `-`）。 | 0 | 未创建 | 【修改项目别名】 |
| `brief_too_large` | 任务目标 `{bytes}` 字节（上限 4096 字节）或包含不允许的控制字符。 | 0 | 未创建 | 【精简任务目标】 |
| `invalid_acceptance` | 验收条件第 `{index}` 条为 `{bytes}` 字节（上限 512 字节，约 170 个汉字），或条数不在 1–8 条内。 | 0 | 未创建 | 【编辑验收条件】 |
| `weak_acceptance` | 第 `{index}` 条验收条件暂时无法用代码自动检查（如中文文件名未识别或描述性语句），自动验收不会通过。 | 0 | 未创建 | 【改写为可判定条件（给出示例）】（不提供“硬判通过”按钮；若未来允许人工复核路径，明确提示最高只到 `needs_review` 且需二次确认） |
| `allowlist_too_many` | 网络白名单共 `{count}` 个域名，超过当前最多 `{limit}` 个域名的限制。 | 0 | 未创建 | 【精简白名单域名】 |
| `allowlist_blocked_target` | 白名单包含不允许的内网、回环或元数据地址 `{domain}`。 | 0 | 未创建 | 【移除该地址】 |
| `instance_type_not_allowed` | 所选环境规格 `{spec}` 不在允许范围内。 | 0 | 未创建 | 【改用推荐规格】 |
| `concurrency_queue_timeout` | 排队等待空闲云端环境超过 `{time}`，已取消本次排队，未启动容器。 | 0（排队不计费） | 未创建容器 | 【重新排队】【改在我的电脑上运行】 |
| `desk_active_limit` | 当前已有 12 个进行中的派工工单（上限 12），请先处理或取消部分旧工单。 | 0 | 未创建 | 【查看进行中的工单】 |
| `insufficient_free_no_preauth` | 免费运行时长已用完，且未设置超出预算上限，未启动环境。 | 0 | 未创建 | 【查看价格说明】【稍后再试】（账本未落地阶段不提供付费开跑按钮） |
| `free_runtime_exhausted_paused` | 免费运行时长已用完，已按约定停表并暂停。你可以设置上限后继续，或保存现场结束。 | 暂停前已运行秒数计入免费池，暂停期间 0 | 现场保存中/已保存到私有存储 | 【按 `{price}` 单价继续（设上限）】【保存现场并结束】 |
| `container_start_timeout` | 云端环境启动超时（平台原因），未产生运行费用。 | 0（平台故障免单，不扣免费池） | 清理并销毁未完成环境 | 【免费重跑一次】【改在我的电脑上运行】 |
| `env_selfcheck_failed` | 云端环境网络隔离或证书自检未通过，已拒绝运行仓库代码并销毁环境。 | 0（平台故障免单） | 立即销毁，未执行代码 | 【免费重跑一次】【查看自检详情】 |
| `setup_failed` | 环境准备或依赖安装失败（退出码 `{code}`）：`{summary}`。已停止，未在残缺环境继续执行。 | 平台预装故障 0（免单）；仓库自身安装脚本/未放行域名导致按规则计已运行秒数（文案分别写明） | 已保存失败日志后销毁 | 【查看失败日志】【按原配置重试】 |
| `push_failed` | 分支 `{branch}` 推送失败（`{detail}`，未强制覆盖远端）。你的代码已打包保留。 | 实际运行时长按规则计，重试推送本身 0 运行费 | 容器已销毁，commit bundle 已存私有存储 | 【仅重试推送】【下载 bundle】 |
| `pr_create_failed` | 分支 `{branch}` 已推送成功，但创建 Draft PR 失败（`{detail}`）。代码已在远端，不会丢失。 | 重试建 PR 0 运行费（不重跑容器） | 分支保留在用户 GitHub 仓库 | 【仅重试创建 Draft PR】【打开分支链接】 |
| `cleanup_pending` | 已取消并停止计费。环境销毁确认超时，平台正在后台强制清理并重试。 | 0（停表时刻后不再计费） | 现场包保存状态 `{wip_status}`，销毁重试中 | 【下载已保存现场】【刷新销毁状态】 |

表后两个非错误场景补充：**零代码改动**（不推空分支、不开空 PR，显示“本次未产生代码改动”并给验收结论与 `destroyed_at`）；**现场包已过保留期**（下载按钮置灰并标明到期时间 `wip_expires_at`，已推送的分支/PR 仍在，可点【基于原提交重新运行】，走新 `attempt`/新 `task_id`）。

### 11.7 云端详情页、计费时间线与隐私边界

- **顶部常驻双徽章**：计费徽章：`计时中`（绿）/ `已停表（等待审批）` / `已停表（等待回复）` / `已停表（已结束）` / `已取消、已停表`；环境徽章：`排队中` / `环境运行中` / `现场保存中` / `环境已确认销毁（destroyed_at）` / `环境清理中`。明确把“已取消已停表”与“环境已确认销毁（`destroyed_at`）”分开。
- **纵向阶段与计费时间线**：预检确认（0 计费）→ 排队（0 计费）→ 环境启动与自检（口径与拍板项 7 一致，自检失败 0 计费）→ 环境准备/拉代码与依赖安装（setup 建议计入并在确认卡写清）→ 实际执行（计时中）↔ 等待审批/等待用户（已停表）→ 独立验收（建议平台承担不计用户秒数，确认卡写清）→ 推送分支/创建 Draft PR → 保存现场与销毁（0 计费）。每段显示起止时间与累计计费秒数。
- **四个信息页签**：【交付与验收】（分支链接、Draft PR 链接、逐条 7 族 `checkResults` 与状态、执行平台标签 `linux/amd64`、零 diff 标记）、【日志】（分页/有界读取，服务端二次脱敏）、【现场包】（WIP 包大小、SHA-256 摘要、下载按钮、到期时间 `wip_expires_at`）、【费用明细】（免费抵扣秒数、计费秒数、超出单价、金额、价格版本号；运行费单独一行，模型 token 费链接到模型账单，绝不混成一行）。
- **权限边界（#174）**：用量、免费额度消耗与费用明细对组织管理员可见；**执行日志正文与 WIP 代码包可能含成员代码与对话细节，默认只对发起派工的成员本人可见**（对齐 #174 组织管理员默认看不到成员对话内容的原则），管理员查看需用户显式分享授权或未来安全审计策略拍板。下载接口每次请求重新鉴权校验归属（防猜 `run_id` 的 IDOR）。
- **续跑/重跑按钮语义**：【基于上次现场继续】【按原配置重跑】【平台故障免费重跑】都新建 `attempt + 1`、新 `run_id`/`cloud_run_id`、新 `task_id`（新 `Ticket`）、新专用 `CloudRun` DO 和全新容器，挂同一 `root_dispatch_id` 共享免费池。续跑从 `base_commit_sha` 或上次分支 commit 拉代码，应用校验过 SHA-256 的 WIP 包（检查未过 `wip_expires_at`、基准 SHA 匹配）；恢复失败明确报 `restore_failed` 并提供下载补丁/从原基线重来两个选择，绝不静默丢改动重跑。

## 十二、未来实装文件地图、测试门禁、门禁真实性与回滚/收敛

本节列出的代码文件、SQL 迁移、脚本和测试全部是未来实装阶段的规划，不属于本次文档提交。本次只新增或修改 3 个 `docs/` 下的 Markdown 文件，不删除任何现有代码。

### 12.1 未来文件地图表

| 文件 | 未来改什么 | 关键约束 |
| --- | --- | --- |
| `cloud/wrangler.toml` | `main` 改 `"entry.js"`（`[build] command` 仍 `worker-build --release --locked` 输出 `build/`）；`[[containers]]` 写 `name`、`class_name = "CloudRun"`、`scheduling_policy = "durable_object"`、`[containers.images.base]` 预构建 digest `image`；保留 `Account` 的 `[[migrations]] tag="v1"` 并新增 `CloudRun` 的 `[[migrations]]`；`[[durable_objects.bindings]]` 加 `CLOUD_RUNS` | **不用 `exports`**（与 `migrations` 互斥），不写 `instance_type`/`max_instances` |
| `cloud/entry.js`（新增薄 JS 入口） | re-export `./build/index.js` 的 `default`、`Account`、`CloudRun`；导出 `CloudGitReadProxy`、`CloudAllowlistProxy`、`CloudDenyProxy`（均 `extends WorkerEntrypoint`） | 身份只从 `this.ctx.props` 读；`props` 只放 `run_id` 等非长期密钥字段；ACL 按角色固定 |
| `cloud/migrations/0024_cloud_runs.sql`（编号取实装时 `cloud/migrations/` 当时最大号 +1；当前最大 `0023_notice_center.sql`） | 新建 `cloud_runs`、`cloud_run_preflights`、`cloud_run_events`、`cloud_run_commands`、`cloud_runtime_price_versions` 与管理员免费额度配置表 | **只新增迁移，绝不修改历史 SQL**；JSON 编码统一 `kiana-json`（带 `schema_version`） |
| `crates/kiana-pm-core/src/lib.rs`、`conversation.rs`、`src/tests.rs`（首选方案 A） | 新增 `Desk::create_external_ticket` 窄方法（复用 `new_ticket` 校验，显式设 `device = Some(CLOUD_TARGET_ID)`）并在 `src/tests.rs` 写单测调用 | 不改 `State`/`Ticket`/`Request`/`Action`/`Desk` 任何 serde 字段，不改 `routing.rs`；单测调用过 `report_unused` |
| `cloud/src/service/relay/pm.rs` | `pm_request`：`Decide` 对 `CLOUD_TARGET_ID` 跳过 `self.socket`（`:486`）保留 `approval_seen` 与 `:517-535` 审计；`Cancel` 转云端幂等取消；拒绝 `Choose`/`Redispatch` 操作云单；outbox 在 `send_job` 前截获全部云 Outbound（`pm.rs:560` 对非 TaskDispatch/TaskCancel 的 `send_job` 错误会 `return Err(err)` 把已提交状态报成失败，必须截走）。新增 `pm_cloud_event`/`pm_reply_locked` 与内部 `/pm/cloud-event` 路由（校验 loopback `props` 内部来源而非自报头） | 锁内用 `pm_reply_locked` 防重入死锁；`schedule()` 在有活跃云单/待投指令时调度 DO alarm（`relay.rs:453`） |
| `cloud/src/service/relay.rs` | `sweep`/`pm_alarm` 在 **`pm_lock` 之外**（防锁顺序死锁）对账 `cloud_runs`：补投 `pending_start`/`stop_requested` 指令、清理过期 `cloud_run_preflights`、重试 `cleanup_pending`；把“存在非终态云单或未投递云指令”计入 `alive`（`:491`） | 补投失败退避依赖下一次 alarm；不让 `Desk` 内存 `out` 承担可靠投递 |
| `cloud/src/service/relay/cloud_run.rs`（及 `cloud_run/` 子模块）、`cloud/src/cloud_run_policy.rs`（及子文件）、`cloud/src/lib.rs` | `CloudRun` DO（`#[durable_object]`，挂 `mod service` 下）与协调器；所有不依赖 `worker::` 的纯逻辑（时间片计费与一次舍入、免费池扣减与平台故障回补幂等、超额暂停判定、白名单规范化与匹配真值表、SSRF IP 禁段、敏感文件排除与 WIP 过滤）放顶层 `cloud_run_policy` 模块 | `mod service` 仅 `#[cfg(target_arch = "wasm32")]` 编译，native `cargo test --lib` 不编它；故 `cloud_run_policy` 用 `#[cfg(any(test, target_arch = "wasm32"))] mod cloud_run_policy;` 挂载（同 `catalog`/`domain`/`route` 模式），只依赖标准库、`serde`、`kiana-json` |
| `cloud/src/service/capabilities.rs` 与 `cloud/src/service.rs` | `authorized_path` 加精确路径 `"/api/pm/cloud-capabilities"`、`"/api/pm/cloud-runs"`、`"/api/pm/cloud-runs/preflight"` 与前缀 `"/api/pm/cloud-runs/"`；`service.rs` 把上述路径鉴权（首期 `console_data::authorize` 限浏览器会话）后转发到 `Account` DO 内部路由 | `public()`（`/api/capabilities`）**不改**；`/api/pm` 精确匹配不会放行子路径，必须显式加白名单 |
| 平台侧受信推送器与独立验证器（原生侧） | 推荐独立原生验证容器跑原生验证镜像（链接 `kiana-core` 验收模块与 GitHub REST 客户端），产出带平台签名的验证回执给 `CloudRun` DO，并用平台侧写 token 推分支/建 Draft PR | wasm Worker 跑不了 `git`/`cargo test`；验证与推送成本平台承担不混用户运行秒数（资源形态列拍板） |
| `crates/kiana-core/src/acceptance.rs`、`receipt.rs`（新模块）与 `crates/kiana-session/src/acceptance.rs`、`checks.rs` 等 | 下沉纯验收判定与收据基础类型（可见性清单见 6.3），`kiana-session` 保留 `pub use` 并在根 workspace 非 import 代码真实调用 | `kiana-core` 保持 L3（或同步更新 `ARCHITECTURE.md`/`ARCHITECTURE_OVERVIEW.md` 层号表过 `_layer_errors`）；过 `report_unused` 与 clippy |
| `cloud/web/pm.js` 与 `cloud/web/pm-cards.js` | 确认卡加“在我的电脑上 / 在云端临时环境运行”单选（不污染 `view.devices`）、预检与确认调用、详情面板（时间线、费用、两段式取消/销毁、错误码映射）；`pm-cards.js` 识别 `CLOUD_TARGET_ID` 显示“云端临时环境” | 文案用 `pmText(zh, en)`；新增前端交互须同步新增/扩展 `cloud/test/cloud_pm_web.test.mjs`（`npm test` 自动跑 `cloud/test/*.test.mjs`） |
| `cloud/scripts/deploy.mjs`、`cloud/test/fixture.mjs`、`.github/workflows/cloud.yml` | digest `image` 路线下默认非容器测试通过 `fixture.mjs` 已有的 `mapRuntimeConfig`（`:85`）剥离 `[[containers]]` 块，无 Docker 环境跑全套现有测试不 `skip`；容器专项测试用专用本地配置构建镜像 | 默认关闭时业务代码在开关关闭分支**根本不触碰 `state.container()`**，只有容器专项测试开开关配本地容器，避免剥离后 DO 调 `state.container()` 为 `None` panic |

### 12.2 D1 迁移字段与 SQL/serde 纪律

- `cloud_runs` 列：`run_id`/`cloud_run_id` 主键、`account_id`、`org_id`、`root_dispatch_id`、`task_id` UNIQUE、`attempt`、`parent_task_id`、`repo_id`、`base_branch`、`base_commit_sha`、`branch_name`、`pr_number`、`pr_url`、`phase`、`access`、`network`、`allowlist_json`、`allowlist_version`、`instance_spec`、`image_digest`、`price_version`、免费时长/单价/阈值快照列、`preapproved_overage_seconds_cap`、`on_free_exhausted`、`dispatch_state`（`pending_start`/`starting`/`running`/`stop_requested`/`stopped`）、`billing_stopped_at`、`accumulated_billable_ms`、`platform_compensation_ms`、`platform_failure_reason`、`billable`、`hard_deadline_at`、`wip_r2_key`、`logs_r2_key`、`wip_sha256`、`wip_truncated`、`wip_expires_at`、`workspace_saved`、`container_started_at`、`destroy_deadline_at`、`destroyed_at`、`destroy_reason`、`destroy_evidence`、`created_at`、`updated_at`；索引 `(account_id, phase)`、`(root_dispatch_id, attempt)` UNIQUE、`(dispatch_state)`。
- `cloud_run_preflights`：`preflight_id` PK、`account_id`、`confirm_token_hash`、参数与预检结果 JSON、价格快照、`expires_at`（TTL 索引）。
- `cloud_run_events`（只追加审计/时间片）：`event_id` PK（幂等键）、`run_id`、`seq`、`from_phase`、`to_phase`、`started_at_ms`、`ended_at_ms`、`billable_delta_ms`、`reason_code`、`created_at`。
- `cloud_run_commands`（持久指令队列）：`command_id` PK、`run_id`、`kind`、`payload_json`、`delivered_at`、`acked_at`、`attempt_no`。
- `cloud_runtime_price_versions` 与管理员配置表：若 #180 价格表先落地则复用其非 token 项扩展迁移，不另起冲突表；整数纳美元列、成本价与售价分列、`effective_at`、版本 UNIQUE。
- 编码纪律：JSON 列在 Rust 侧统一用 `kiana-json`（带 `schema_version`），禁用 `serde_json::to_string`/`to_vec` 存盘（注意 `scripts/check_architecture.py --check-serde` 的 `source_patterns` 目前只扫 `crates/` 不扫 `cloud/`——纪律照守，不能依赖脚本替自己兜底）。SQL 迁移只新增、只 additive 加表加列，**绝不修改或重跑已合入的历史迁移 SQL**，支持新旧 Worker 灰度共存。

### 12.3 `cloud/` 下门禁真实覆盖范围（诚实边界）

- `precheck.json` 对 `cloud/**/*.rs` 自动跑的编译相关项主要是 `cargo fmt --check` 与 `cargo clippy --locked --target wasm32-unknown-unknown --lib --no-deps -- -D warnings`（只查 `lib` 非测试代码，且 `mod service` 仅 wasm 编译），CI `cloud.yml` 还会跑 `cd cloud && cargo test --locked --lib` 与 `npm test`，`precheck.json` 另有提醒 `npm run console:check`。
- `ratchet`（600 行文件/120 行函数/150 行测试限制）、`--check-serde`、`--check-dag`、`report_unused.py`、`check_cpo`（`cpo`）、`check_i18n_catalog.py`（只管 `kiana-selectors/assets/locales`）、`check_wasm_portability.py`（`CORE_CRATES`）等脚本**不自动扫 `cloud/`**（已核对 `check_architecture.py` 与 `report_unused.py` 的扫描范围）。这**不**意味着可以放宽松：在 `cloud/` 同样按新生产文件 ≤600 行、函数 ≤120 行、禁 `serde_json::to_string` 存盘、依赖无环、不写无调用 `pub` 的纪律执行。
- `crates/` 下新增 `create_external_ticket` 和 `kiana-core` 下沉会触发 `precheck.json` 的 `crates/**` 全档（`--check-dag`、`--check-serde`、ratchet、`report_unused`、层号等）。`report_unused` 必须在根 workspace 有非 import 调用（`kiana-pm-core/src/tests.rs` 单测与 `kiana-session` 内部调用）。
- `check_tests_wired.py` 只核对测试接线，不管 `cloud/**/*.rs` 单测。实装者除 `python3 scripts/precheck.py` 外**必须主动在 `cloud/` 跑 `cargo test --locked --lib`、`npm run build`、`npm run console:check` 和按 `17-account-pm.md:59` 配好 `KIANA_TEST_BIN`/`KIANA_PLAYWRIGHT` 的 `npm test`**（`cloud/test/*.test.mjs` 由 `npm test` 跑，不许加 `skip`）。涉及 DO 重启、alarm、`ctx.exports`、`state.container()` 的恢复测试**必须用 `wrangler dev` 集成测试**，不能用纯内存 mock 单测冒充。

### 12.4 L1–L4 四层测试门禁表

| 测试层 | 环境与命令 | 必测场景 | 对应验收 |
| --- | --- | --- | --- |
| L1 离线单元测试 | 根 workspace `cargo test --locked -p kiana-pm-core` / `-p kiana-core` / `-p kiana-session`；云端纯逻辑 `cd cloud && cargo test --locked --lib` | `create_external_ticket` 产 `device=Some(CLOUD_TARGET_ID)`、0 本机 Outbound、不触发 quick_reply/拆单、12 上限正确报错；传普通 `devices` 给 `select_with_history` 永不选中云端（本机全离线 + 云端开关开 → 仍 `no_eligible_device`/`queued`），`autoRead` 不产生云派工；计费纯函数（审批开→停表、审批关→起表，多次暂停只累计真实执行毫秒；整单一次舍入；价格锁定后改配置不影响旧 run；同一补偿 `event_id` 重放 100 次只回补一次；`root_dispatch_id` 共享免费池下拆 8 子单/重跑 20 次/取消 50 次总扣减 ≤ 实际执行毫秒且不重置；预授权上限到点即停）；白名单真值表与 IP 禁段、50 域名预算、敏感文件排除与 symlink 拒绝；`kiana-core` 下沉后原有 `kiana-session` 7 族/符号链接/`Undecidable` 测试全过 | 默认关闭、复用状态机、计费与防刷、同标准验收 |
| L2 本地端到端与协议兼容（`wrangler dev` 集成） | `cloud/test/*.test.mjs`（`cd cloud && npm test` + 本地 `wrangler dev` + mock GitHub 上游；非容器套件无 Docker 也全绿） | 各预检失败路径（quick_reply 文本、`@` 多行、空验收、超 512 字节中文、`Undecidable`、远端 SHA 不存在）不建 `Desk` 单、不占 12 名额、不扣费；预检放弃 10 分钟过期清理且期间快照无新增 `Ticket`；确认后 `Ticket.device == "cloud-ephemeral"`；`confirmed:false` 或指定本机 `device` 的 `Choose` 劫持被拒，`Redispatch` 被拒；未改结构 `Desk` 反序列化兼容；审批全链路（`ApprovalRequest` 经 `pm_cloud_event`/`pm_reply_locked` → 用户 `Decide` 不 409 `device_offline` → `pm_console_approval_decisions` 写 `actor_kind="browser"`、`outcome="once"/"deny"` 且 `tool` 正确不重复 → `cloud_run_commands` 投递到模拟 agent → `ApprovalClosed` 回流写 `executor/closed`，主键 `INSERT OR IGNORE` 不冲突，期间 `Ticket.state` 为 `running` 但计费停表）；取消/超时后逐帧容错（一条畸形/过期帧不影响后续有效事件）、`late_result` 至多一次、云端详情仍完整返回结果与费用；push/PR 分开重试、零 diff 不建 PR、不 force push、容器 `git-receive-pack` 403；未加 `authorized_path` 新路径返回 404、加后未登录 401、跨账号访问详情/WIP 下载 403/404（IDOR）；DO 进程重启（`wrangler dev` 重启场景）后重挂 monitor/补投命令且 `<job_id>.exit` 防重复执行 | 特殊设备接入、审批投递、回执不变、权限边界 |
| L3 安全与对抗测试（独立安全报告留档） | 隔离测试环境 + 对抗 fixture 仓库 | 跨组织与同账号跨工单容器互访文件、进程、`/proc`、localhost 端口、缓存、R2 对象、`run_id` 全失败；恶意 `postinstall`/`build.rs`/测试代码尝试读 env 与 `/proc/*/environ`、`git credential fill`、抓 `Authorization`、请求 `169.254.169.254`/`168.63.129.16`/RFC1918/IPv6 私网、DNS rebinding（TTL=0）、伪造 `Host`/`X-Run-Id` 头、`https://allowed.com@evil.com/`、跨域 302 偷 token、SSH 22 直连、裸 TCP/UDP/DNS 隧道外带、`git push origin HEAD:main`（`git-receive-pack` 应 403）全部失败，全链路日志/回执/模型上下文/R2 grep 不到完整 installation token；正常完成/硬超时/取消/超额拒续/紧急关停五路径销毁 SLA 内落 `destroyed_at`，代理注入 100% 被拒、token 已吊销、`workspace_saved` 与 R2 SHA-256 一致（超大 WIP 截断时源码 diff 在且 `truncated:true`）；防刷对抗（拆单、反复取消、伪造日志“platform error”、故意 OOM、超 128 窗口重放幂等键、并发抢信号量）全挡住；同一 fixture + 7 族条件在本机与云端 `checkResults` 及 `delivery.rs` 终态完全一致；agent 跑通测试后改坏代码，验证器在干净 checkout 重跑判不通过 | #187 验收 1、2、3（隔离、凭据、网络、验收可信） |
| L4 真实 Cloudflare 付费账号实测门禁 | `wrangler dev --local` 通过不算数；前置 #185、#455、ADR 获批、spike 预算获批 | Rust wasm 侧全部 extern/`Reflect` 绑定（原始 `start` 参数对象、`images` 读取、`interceptOutbound*` Promise、`ctx.exports` loopback 工厂转 `Fetcher`）在 wasm32 编译与真实账号部署后实测通过；`durable_object` policy 下 `enableInternet:false` 与拦截器真实行为（80/443 非白名单是否 403、非 80/443 与 UDP 是否出不去、DNS 行为）与 128 entries 实际扣减；5 类客户端 MITM CA 实测：`git`、`curl`、`npm`/`node`、`pip`（`REQUESTS_CA_BUNDLE`）、`cargo`（确认是否 rustls 不认 CA 环境变量，不通则阻断对应预设）；`monitor()` 在退出码 0、非零、`destroy(reason)`、OOM、未运行五种情况的实际 resolve/reject 值与 `destroy()` 后实例真实消失/计费停止核对；典型任务（小 Node 测试、中型 Rust crate 编译）冷启动、active CPU、provisioned 内存/磁盘、egress、DO、Workers Logs/Observability、R2 与 `get_tcp_port`/代理字节计费的**真实账单成本实测**（与 CF 账单对账）形成报告交用户拍板定价；真实 GitHub App token 签发/过期前续签/主动 revoke 即时失效与 SAML SSO/IP 白名单报错码核对 | 拍板项 2、3、6 定价与上线依据 |

### 12.5 分阶段收敛与删除前置条件

| 阶段 | 目标与前置 | 做什么 | 收敛/删除什么（含删除前置条件） |
| --- | --- | --- | --- |
| 阶段 0（本次 #552） | 用户批准写默认关闭 ADR 设计稿 | 只改 3 个 Markdown 文件；ADR-020、`standing.md`、`wrangler.toml` 不动；#187 保持 open | **本 PR 一行代码不删、不写** |
| 阶段 1（前置基建与成本 spike） | #180/#181 第一版账本与价格版本、#185、#455（free 套餐验证已有链路）；用户单独批准小额有上限的 Workers Paid + Containers spike 预算 | 最小容器技术 spike：只验证原始 `start` 参数、loopback 代理、`get_tcp_port` 与 MITM `git`/`cargo` 兼容，不接 PM 派工 | spike 临时脚本在正式模块 L1–L3 测试全绿且无其他引用后删除（写入实装 PR 说明） |
| 阶段 2（另立实装 issue） | 用户拍板 ADR-020 修订、平台写权限、付费预算、`create_external_ticket` 与验收下沉方案 | 落地三层默认关闭开关、`CloudRun` DO、`cloud_runs` 迁移、outbox 云分流与 `pm_cloud_event`、只读代理 + 平台侧 push/Draft PR、验收模块下沉；只开放“免费池内运行、超额默认暂停（不产生超额应收）”模式 | ① `kiana-session` 原 `acceptance.rs` 判定本体与 `checks.rs` 的 `summarize`/`CheckResult`/`consistent` 在迁入 `kiana-core` 且本机全量测试通过后**删除重复实现，只留薄包装/`pub use`**（前置：根 workspace 调用方全切新模块、`cargo test -p kiana-session` 与 `report_unused.py --check` 通过）；② 容器 agent 直接调用 `kiana-tools` 的 `ExecutionEnv`/`LocalExecutionEnv` 执行接口，进程组取消若需补齐则作为共用工具下沉 `kiana-tools`，删除容器侧重复 shell wrapper |
| 阶段 3（灰度与 D06/定价批准） | L4 真实成本报告出来、用户拍板免费时长/单价与 D06 文本 | 组织内灰度 → 按 `docs/wiki/maintainer/cloud-operations.md` 的节奏放量（5% → 25% → 100%）；实装 PR 改 `standing.md` D06 后开放对外超额计费 | 不改历史 SQL；账单历史不可变 |
| 阶段 4（稳定后清理） | 全量灰度完成、回滚窗口关闭、无旧客户端依赖 | 清理灰度期临时兼容分支与一次性迁移回填脚本 | 每项清理须满足上述前置条件并单独写明删除证据 |

### 12.6 三层回滚方案（写准真实代码行为）

1. **配置开关回滚（秒级，首选）**：把平台总开关或组织 `cloud_ephemeral_enabled` 置 false。预检和新建云单立即拒绝（目标 10 秒内返回 `cloud_disabled`）；已确认在跑的工单按管理员预设策略安全收尾（跑完当前安全点或立即 drain 销毁；紧急安全事件直接吊销凭据销毁）；前端隐藏云端选项或显示“云端环境维护中”。**绝不把在跑或排队的云单自动改派到本机**（用户想改本机须自己显式重发本机派工）。
2. **Worker 代码回滚（最危险，强制按 runbook 顺序）**：
   - **持久化 serde 兼容**：因为没有给 `Ticket`/`Desk`/`State` 加 serde 字段或枚举值，`pm_console_snapshots` 里带云 `Ticket`（只是 `device` 是字符串 `"cloud-ephemeral"`）的 JSON 可以被旧版 `kiana-pm-core` 正常反序列化——**不会触发 400 `invalid_request`**（字段多余导致反序列化失败才是 `400 invalid_request`；`503 pm_history_version` 只在快照 `version != 1` 时出现，`pm_history.rs:35-37`）。新增 `cloud_runs` 等 D1 表对旧版 Worker 不可见，回滚**绝不删表**。
   - **旧版代码不会自动清理云工单和容器**：
     - `apply_advised` 返回的 `out` 是内存 `Vec<Outbound>`，不落库；旧版重启后 `pm_request`/`pm_alarm` 只遍历**当次新产生**的 `out`（`pm.rs:545`、`:675`），不会把 `Desk` 里已持久化的云 `Ticket` 变成 `out` 重新发。所以旧版既不会调 `send_job` 触发合成 `Failed("dispatch_unavailable")`（那段只在 `send_job` 对当次 `TaskDispatch` 失败时执行，`pm.rs:548-557`），也不会主动停这些工单——它们一直挂到 `expires_at` 被 `expire` 置为 `NeedsReview(expired)` 并占着 12 active 名额。
     - 若用户在旧版点取消产生 `TaskCancel` Outbound，`send_job`（`pm.rs:569-579`）在 `Frame::TaskCancel` 分支先查 `route/<digest>`，云单没写这个 `route` key，直接返回 `Err(EXPIRED)`（走不到 `self.socket`）并被 `pm.rs:559`/`:676` 吞掉——**在旧版下点取消也停不掉容器**。
     - 更根本的是：CF 容器一旦启动就独立运行，**回滚 Worker 代码不会销毁任何已经在跑的 Cloudflare 容器**；且 DO 类 `CloudRun` 若随旧代码从类导出消失，Worker 版本回滚还可能与未清理的 DO 迁移/类引用冲突（`docs/wiki/maintainer/cloud-operations.md` 强调同一窗口共享 D1 schema / DO 类 / 存储格式，回滚只切 Worker 版本、迁移不撤销）。
   - **强制回滚 runbook（硬前提）**：① 先开维护开关拒新云单 → ② 用**当前版本**代码（或独立运维清理脚本/兼容 reaper）扫描 `cloud_runs` 中所有 `destroyed_at IS NULL` 的记录，逐个停表 → 吊销 token/代理资格 →（视紧急程度 drain）→ `destroy()` 并确认 `running() == false` 落 `destroyed_at` → ③ 同时取消或完结 `Desk` 里 `device == CLOUD_TARGET_ID` 的非终态工单（防留到旧版悬挂占满 12 名额）→ ④ 确认活跃云容器数为 0、所有 `CloudRun` DO alarm 已清 → ⑤ 才允许回滚 Worker 代码版本 → ⑥ 若业务等不及排空必须快速回滚，运维预案要求保留一个**不随主 Worker 回滚的独立清理 Worker/reaper**（每 15 分钟由 cron/外部触发，对所有超租约未心跳的 `cloud_runs` 行强制销毁），这是回滚安全的硬前提。
3. **数据与用户资产回滚边界**：回滚后**保留旧容器镜像至少一个回滚保留窗口**（防残留清理任务还要拉镜像，不立即删镜像）；已推送到用户 GitHub 仓库的 `kiana/ticket-*` 分支和 Draft PR 属于用户资产，回滚 Worker **绝不自动删分支或关 PR**；私有 R2 现场/日志包按原 `wip_expires_at` TTL 到期清理并记删除审计；历史价格版本与账单明细不可变（#180），代码回滚不重算历史账单。

## 十三、备选方案与为什么不选

| 备选做法 | 为什么不选（代码或平台依据） | 本设计采用的对策 |
| --- | --- | --- |
| 1. 把云端注册进 `pm_devices()` / `snapshot.devices` 当普通 `Device` | `routing.rs:126-128` `eligible.len()==1` 自动选唯一候选、`:129-134` `history_choice` 自动选，本机全离线时会被自动派上云，违反“绝不自动切换” | 永不进 `pm_devices`，用独立哨兵 `CLOUD_TARGET_ID` 走专用确认入口 |
| 2. 预检阶段先用 `Action::Message` 在 `Desk` 建普通待派工单 | `quick_reply` 建 0 单占 `seen`、多行 `@` 拆单、`draft.route` 可能提前派本机；`device=None` 单会被旧客户端 `Choose{confirmed:false}`（`conversation.rs:249`）绕过确认派本机，放弃确认白占 12 active 名额 | 预检只写独立 `cloud_run_preflights`（10 分钟 TTL），确认后才在锁内一步建绑定 `CLOUD_TARGET_ID` 的 `Ticket` |
| 3. 用 `Action::Redispatch` 预建或重跑云单 | 硬编码 `timeout_seconds: 3600`（`conversation.rs:230`）、`device=None` 重走 `select`、`pm.rs:467`/`pm_history.rs:141-159` `validate_redispatch` 要求父单在 `pm_console_tickets` 且状态为 failed/needs_review/cancelled | 云重跑用独立端点新建 `task_id` 与新 attempt，挂同一 `root_dispatch_id` |
| 4. 给 `State` 加 `Paused` 或给 `Ticket`/`Action`/`WorkDispatch` 加 `cloud` 字段 | `State` 封闭枚举无 `#[serde(other)]`、类型带 `deny_unknown_fields`，滚动发布/回滚时旧二进制反序列化失败返回 400 `invalid_request`（不是 503） | 云状态放独立 `cloud_runs` 表，phase 映射到现有 6 态 |
| 5. 跨 DO 直接调 `core::receive` 用别的 DO 的 `self` 当 `Store`，或绕过 `Account` 直写同一 D1 `desk` 键 | `impl Store for Account` 读写 `history_namespace = self.state.id().to_string()`（`pm_history.rs:21-22`），别的 DO 写的是自己 D1 行；绕过 `Account` 又脱离 `pm_lock`，并发覆盖且不触发 `changed()`/Web Push | 一律经 `ACCOUNTS` stub 内部路由 `/pm/cloud-event` 在 `Account` 实例内持锁处理 |
| 6. 绕过 `pm_reply` 只调 `core::receive` 喂 `ApprovalClosed`，或批量喂帧不容错 | 丢 `pm.rs:646-665` 的 `actor_kind="executor", outcome="closed"` 审计；一条旧帧 `Err` 会让整批不 commit | 拆 `pm_reply_locked` 复用审计，并逐帧隔离错误记 `cloud_run_events` |
| 7. 云审批不改 `pm.rs:486` 的 `self.socket` 检查，在 outbox 补写审批审计 | `self.socket("cloud-ephemeral")?` 必报 409 `device_offline`；outbox 的 `ApprovalDecision` 没有 `tool`（`delivery.rs:292`）且会错写成 `executor/closed` | 在 `pm.rs:486` 对云目标跳过 `self.socket`，保留 apply 前 `approval_seen` 预查 `card.tool` 与 `pm.rs:517-535` 用户审计 |
| 8. 只靠内存 `out: Vec<Outbound>` 派发云启动/取消，重试依赖 `send_job` | `out` 不持久化，commit 后调 DO 前崩溃即丢启动指令且 `Choose` 因 `device.is_some()` 不能再选；云 `TaskCancel` 走 `send_job` 因无 `route/<digest>` 必返 `EXPIRED` | 用 `cloud_runs.dispatch_state` + `cloud_run_commands` 持久指令 + `pm_alarm`/`sweep` 对账补投，云帧在 `send_job` 前截走 |
| 9. 复用 `Account` DO 的 `state.container()` 跑所有云工单 | 一个 DO 只绑一个容器实例，同账号并发工单共享文件/进程/网络 | 每 `run_id`/attempt 一个专用 `CloudRun` DO 对应独立全新容器 |
| 10. 新 attempt 复用旧 `task_id`，或发往 Desk 的消息填容器内部票据 `ticket_id` | `new_ticket` 拒绝重复 `task_id`、`receive` 只 `find` 第一张且非 active/过期丢帧，`bind()` 要求所有消息 `ticket_id` 恒等、`project` 一致 | 每个新 attempt 新建 `task_id` 与新 `Ticket`；发往 `Desk` 的所有 `ticket_id` 统一等于外层 PM `task_id` |
| 11. 把分支 URL/PR 链接/日志塞进 `Ticket.receipt` | 违反 `deny_unknown_fields` 与 `delivery.rs:168-171` 固定 6 键结构及 ADR-020 `:20` | `receipt` 保持 6 键，交付详情走独立鉴权接口与 `cloud_runs` |
| 12. 容器内放 env / URL userinfo / 挂载真 token 文件 / helper 给真 token，或用占位符字符串替换代理 | root 可读 `/proc`/helper/挂载盘；Basic auth Base64 后占位串不以明文出现导致替换失效 | 真 token 只在代理/平台侧，出站代理直接覆写 `Authorization` + 容器 dummy helper + `GIT_TERMINAL_PROMPT=0`；容器 Git 只读 |
| 13. 允许容器内 `git push` 并按 URL path 限制分支 | 目标 ref 在 `git-receive-pack` POST body 的 pkt-line 命令段里，不在 URL 里 | 容器禁 `git-receive-pack`，平台侧受信推送固定 `kiana/...` ref，不 force push，平台侧建 Draft PR |
| 14. 出站拦截先注册 `*` 再注册白名单，或只注册 443，或把 `interceptOutboundHttps` 的 `this` 绑到 `state.as_raw()` | 后于 `*` 注册的域名收不到请求全掉 403；只注册 443 时 80 端口不会走 403 handler；`DurableObjectState` 上没有 `intercept*` 会 TypeError；漏 `binding` 参数直接报错 | `start()` 前按“`interceptAllOutboundHttp` 拒 80 → 具体域名 `interceptOutboundHttps` → 最后 `*`”顺序逐个 await，`this` 取 `container.as_ref()`，写对参数个数，启动出站自检 fail-closed |
| 15. 拿 `ctx.exports.default` 或 `worker-build` 命名类导出当出站代理 handler | `default` 是 Kiana API `router` 不会代理外部域名；`worker-build 0.8.7` 只生成默认入口和 DO 类导出，Rust 导出的普通类不继承 `WorkerEntrypoint` | 用薄受控 `cloud/entry.js` 显式导出 `extends WorkerEntrypoint` 的专用代理类，`ctx.exports.<Class>({props})` 取 loopback `Fetcher` |
| 16. 用 `Ticket.state == Running` 或 `Ticket.expires_at` 计费；免费时长按单发一份、取消退秒或重跑重置池 | 审批等待时 `Ticket.state` 也是 `Running`；`expires_at` 含排队审批墙钟且只算一次；按单送免费可被拆单刷爆，重跑重置可被反复取消白嫖 | 用 `cloud_runs` 时间片按 phase 切分；免费池按 `root_dispatch_id` + 组织周期共享扣减、取消不退已耗秒、D1 持久幂等键 + 启动限流 |
| 17. 把容器登记为普通 `Device` 并让确认时走 `routing::select`/`Choose` 绑定 | 需往 `Choose` 传内存合成 `Device`（`name` 必填、`allow_write`/`allow_network` 在 `Ceiling` 里、`network` 非 `Execute` 被 `permits` 拒后统一报 `Conflict`），且预建单仍可被普通 `Choose` 劫走 | 完全绕开 `routing::select`（窄构造器 `create_external_ticket` 首选，或锁内包装 `Store` 方案 B），预检自行校验权限组合给具体原因 |
| 18. 把超时 WIP/日志写进普通回执，或验收证据由容器内 agent 自报 | 违反 ADR-020 `:20` 与独立验收原则（容器 root 可伪造测试日志与退出码） | WIP/日志进私有加密 R2 + 独立鉴权下载接口（不进 `receipt`），平台验证器在原生干净 checkout 独立重跑并自签 `ExecutionRecord` |

## 待用户拍板项

第 1、2、3 项是 #552 明确要求列出的核心拍板项，未拍板前本设计稿不生效：功能默认关闭、不开通付费套餐、不修改 [ADR-020](ADR-020-ACCOUNT-PM.md) 与[长期决定](standing.md)、不实装容器；第 4–10 项为实装前需一并确认的事项，不影响本设计稿作为纯文档合入。每项按固定四点写：**要决定什么 / 可选方案 / 本设计稿建议（仅供参考，不是决定） / 不拍板时的默认状态**。

### 1. 是否推翻/修订 ADR-020，以及具体修订哪一句

- **要决定什么**：是否允许平台侧拉取代码进一次性云端临时隔离环境，若允许，具体修订 [ADR-020](ADR-020-ACCOUNT-PM.md) 的哪一句、采用补充例外还是推翻原句。逐句列出精确原文供勾选：
  - (a) `:5`：“项目、模型凭据和审批策略留在各自的执行设备。”
  - (b) `:11`（决定 3）：“先持久化工单，再转交已登记的执行设备。设备在本机项目组合中预留任务，通过现有 `work take` 执行。最终验收依据设备上的独立检查。”
  - (c) `:20`：“项目文件、工具执行日志与颁发给其他服务的密钥不应进入普通回执。需要保密的委托可留在受控设备本机。”
  - 顺带核对 `:10`（决定 2）：“它不持有项目路径、设备凭据、进程、扩展、MCP 或文件工具。”——本设计仍保持 `kiana-pm-core` 不持有进程/凭据/文件工具，执行进程放在独立的 `CloudRun` 适配层与容器 agent，不违反 `:10`。
- **可选方案**：
  - **A 维持 ADR-020 一字不改**：云端临时执行环境永不启用，本稿仅存档；
  - **B 做有界例外修订**：在 `:5`/`:11` 补充建议措辞（供用户勾选修改）：“仅当用户在单张工单显式选择‘在云端临时环境运行’且组织已开启该功能时，该工单可交给平台创建的一次性云端临时隔离环境执行，不占用本机项目组合与 `work take` 队列；验收仍按同一套独立检查标准判定”。对 `:20` **普通回执边界不推翻**——坚持 `Ticket.receipt` 不含项目文件、工具日志正文与任何密钥（保持现有 6 键摘要），工具日志和 WIP 现场包通过按工单鉴权的独立详情接口在明确短期保留期内供用户查看下载、到期删除，密钥永不进普通回执也不进沙箱。
  - 请用户勾选：在 B 中选“补充例外”（建议）还是“推翻原句”。
- **本设计稿建议（仅供参考，不是决定）**：推荐 B 的“补充例外”，底线“密钥不进普通回执、不进沙箱”不改。
- **不拍板时的默认状态**：不改 ADR-020 一个字，云端临时执行功能保持永久关闭（默认关闭）。

### 2. 是否批准开通付费 Cloudflare 套餐（Workers Paid）与 Containers 预算

- **要决定什么**：是否批准为容器功能或前期成本实测开通 Workers Paid，以及月度 Containers 预算上限与硬熔断策略。背景事实：Cloudflare Containers 仅在 **Workers Paid（官方参考快照 $5/月基础费，2026-12-26 查阅，非 Kiana 售价，真实账号未测）** 及以上套餐提供，Free 套餐不可用；月内包含的内存/vCPU 分钟/磁盘 GB-hours 赠送额度与超出参考单价（详见第十章 10.4 参考快照），外加公网 egress、Durable Objects、Workers、Workers Logs/Observability（官方参考 2026-12-01 起计费）、R2 存储等费用（均为官方参考快照、非 Kiana 售价、实装前复核）。关联现实：#455 目前用户只批了 `free` 套餐实测已有链路，而容器实测本身就要付费套餐——所以“测出容器实际运行成本”本身需要先有一个小额预算动作。
- **可选方案**：
  - **A 暂不批准任何付费**：本稿纯存档；
  - **B 先只批准一个严格限额的小额实测 spike 预算**：含 Workers Paid 开通与 Containers 预算硬上限、月度告警与达到预算自动拒新单阈值，具体金额由用户填 `___`——用来产出真实成本报告，再决定正式定价；
  - **C 直接批准 Workers Paid + 月度运行预算上限**：金额由用户填 `___`。同时确认月度预算硬熔断策略（到预算拒新单时，进行中工单是否安全 drain 收尾后销毁，建议“拒新单 + 进行中安全收尾”）。
- **本设计稿建议（仅供参考，不是决定）**：推荐 B（先小额受控 spike 实测成本，不直接放开大预算）。
- **不拍板时的默认状态**：不开通付费套餐、不花 Containers 费用、不实装。

### 3. 免费运行时长与超出单价的定价（及发放口径）

- **要决定什么**：先写明**用户已拍板、本稿不再重问的原则**：每张工单送一段免费运行时间、超出部分在账单单独列一行（不与 token 费混）、模型仍按 token 收费；免费时长与单价由管理员配置、数值等实测成本后定；只计实际运行时间（等待审批、等待用户回复、排队不计）；平台故障重跑不收费不占免费额度；派工前显示免费时长与超出单价、快用完时提醒、超出后是否继续由用户事先选择且默认暂停并询问。留给用户拍板填写的**具体数值与口径**（数值栏全部为 `待实测成本后由用户确定`）：
  - 每根派工任务共享免费运行秒数 `cloud_runtime_free_seconds_per_root_dispatch`：`___`（`待实测成本后由用户确定`）；
  - 超出后每秒单价 `cloud_runtime_overage_price`（是否按实例规格档位分价也请勾选）：`___`（`待实测成本后由用户确定`）；
  - 免费池发放与防刷口径选项：A 仅按根派工任务共享免费池；B 根派工共享池 + **组织（账号）每周期免费总池双重上限**（周期选自然月 UTC 或账单周期）——本设计建议 B（防拆单最彻底）；组织周期免费总额数值：`___`（`待实测成本后由用户确定`）；
  - 接近用完提醒阈值与单工单默认最大预授权超额上限建议值：均为 `待实测成本后由用户确定`。
- **可选方案**：上述根派工池 vs 根派工池+组织周期总池；是否按规格分档单价；周期口径选自然月 UTC 或账单周期。
- **本设计稿建议（仅供参考，不是决定）**：采用双重池（根派工共享池 + 组织周期总池）防拆单；数值等拍板项 2 的 spike 实测出包含 egress/DO/日志/provisioned 驻留在内的完整单位成本后再填。
- **不拍板时的默认状态**：不对外收运行时长费、不开超额扣款、不实装计费。

### 4. `standing.md` D06 文字同步确认

- **要决定什么**：当前 D06 原文为“云端按 token 用量计费，不按次数”（`standing.md:14`）；#174 第 2 条已给可选云端执行环境留出非 token 例外说明，#180 第 8 条规定云端执行环境超时运行时间单独按秒计价不折算 token，#277 用户已批准另一个按次搜索例外（明确由 #277 PR 修改 `standing.md` D06）。是否同意未来实装运行时长计费前，由对应实装 PR 在 D06 文本中明确补充“云端临时执行环境运行时长按秒单独计价”例外。建议措辞：“云端按 token 用量计费（经用户拍板的例外：可选云端执行环境运行时长按秒单独计价、另列账单项；以及模型上游按次收费的联网搜索等工具按次单列），不按工单次数收费。”实际修改时与 #277 已合入文本合并而不覆盖其例外。
- **可选方案**：同意未来实装 PR 补充 D06 例外文字 / 维持 D06 不动（则云端运行时长费永不实装）。
- **本设计稿建议（仅供参考，不是决定）**：同意在未来实装 PR 中由用户确认后补例外文字，并在 #277 合入文本基础上合并；本设计稿阶段不改 `standing.md`。
- **不拍板时的默认状态**：不改 `standing.md`，D06 保持原文，不开运行时长费实装。

### 5. 平台侧写权限与 Draft PR 授权范围

- **要决定什么**：是否批准 GitHub App 在**平台侧**（非容器内）持有目标仓库 `contents: write`（只推服务端固定 `refs/heads/kiana/...`、不 force push）与 `pull_requests: write`（只建 Draft PR）；PR 作者用 GitHub App bot 身份还是用户 OAuth 身份；是否允许自动推 WIP 分支到远端（建议默认不推 WIP 分支到远端，只存私有加密 R2 现场包，或作为用户可勾选项）。
- **可选方案**：仅本地下载补丁/bundle（不授平台写权限）/ 平台侧受限写权限（固定 ref + Draft PR）；PR 作者 App bot 或用户 OAuth；WIP 仅 R2（默认）或可选推 WIP 分支。
- **本设计稿建议（仅供参考，不是决定）**：批准平台侧受限 `contents: write`/`pull_requests: write`（默认不加 `workflows` 权限），PR 用 GitHub App bot 身份，WIP 默认只进私有加密 R2。
- **不拍板时的默认状态**：不授平台写权限——即使未来实装，也只能产出本地下载补丁/bundle 供用户自取，不推分支、不建 PR。

### 6. 资源默认档位、并发上限与墙钟/销毁 SLA

- **要决定什么**：默认实例档位（建议 `standard-2` 起步，是否按任务类型选档）；单账号默认并发数（建议 1–2 可配）与平台全局并发上限策略；墙钟兜底 `hard_deadline_at`（建议 24 小时仅作兜底，具体待拍板）；等待审批/用户回复多久后自动 drain+销毁（建议 60 秒起可配）；WIP/日志包保留天数（建议 7 天，到期自动删并记证据）；正常 drain 窗口与销毁 SLA 目标秒数（建议 drain 60–120 秒 + 销毁余量，具体秒数为建议值待实测调整）。
- **可选方案**：按建议值起步可配 / 用户自定各数值。
- **本设计稿建议（仅供参考，不是决定）**：采用上述建议起步值并在 L4 实测后调优。
- **不拍板时的默认状态**：不实装（所有数值仅为设计建议）。

### 7. 免单边界与 setup/自检计时口径

- **要决定什么**：确认平台故障白名单/黑名单、用户代码 OOM 与配置白名单不全不免单；第三方（GitHub/包源）5xx 故障是否给首次免单重试（建议：有平台侧 5xx 记录时首次自动退避重试免环境运行费）；setup（依赖安装）与独立验证阶段是否计入用户计费运行时长（建议 setup 计入且派工前明示、平台独立验证与 drain 不计入，由用户确认）。
- **可选方案**：接受建议口径 / 调整 setup 或第三方 5xx 计费口径。
- **本设计稿建议（仅供参考，不是决定）**：按上述建议口径并在确认卡明示。
- **不拍板时的默认状态**：不实装。

### 8. 工程适配路线与依赖固定授权

- **要决定什么**：确认采用“薄受控 `cloud/entry.js` 导出 `WorkerEntrypoint` 代理类 + Rust 最小 `extern`/`Reflect` 调原始容器 API + `get_tcp_port` HTTP 调容器内原生 agent”路线（保持 `worker = "=0.8.7"` 不动）；若实装验证发现 Rust `wasm_bindgen` 调用链不通，是否授权调整为薄 JS Service Binding Worker 或评估 `worker` crate 升级（升级依赖须单独审批并同步 `Cargo.lock` 与三 SDK 兼容核对）。以及是否同意在 `kiana-pm-core` 增加只加函数不改 serde 的 `Desk::create_external_ticket`（或选 `kiana-pm-core` 零改动的 `Store` 包装方案 B）与 `kiana-core` 验收/收据模块下沉（含可见性提升和 `summarize` 共用、保持 L3 或同步更新架构层号表）。
- **可选方案**：Rust extern 直连路线（首选）/ 薄 JS 代理 Worker 备选；`create_external_ticket`（A）/ `Store` 包装（B）；下沉 `kiana-core`（首选）。
- **本设计稿建议（仅供参考，不是决定）**：首选 Rust extern 小模块 + `create_external_ticket`（A）+ 下沉 `kiana-core`，`worker` 版本保持 `=0.8.7`。
- **不拍板时的默认状态**：不实装、不改依赖与核心 crate。

### 9. 验收口径、权限开放面与日志隐私边界

- **要决定什么**：确认 #187“本机与云端验收标准相同”指同一 `acceptance_criteria` 文本、同一 `evaluate_acceptance`/`summarize` 与 `delivery.rs` 判定代码（云端固定 `linux/amd64`，跨 OS 差异由仓库 CI/本机复验补充并在 PR 标注）；确认首期是否只开放浏览器派工与云端详情（CLI 后续再加）；确认组织管理员默认只看用量与费用元数据、不默认看成员日志正文与 WIP 包（对齐 #174）。
- **可选方案**：接受上述统一口径与权限边界 / 另行指定跨平台或权限范围。
- **本设计稿建议（仅供参考，不是决定）**：全部接受上述口径。
- **不拍板时的默认状态**：不实装。

### 10. 实装启动条件与 #187 状态确认

- **要决定什么**：确认严格按 #187 负责人 2026-12-25 评论执行：#185 完成、#455 真实账号链路验证完成、本 ADR 获批、实测容器成本与预算获用户批准后才另立实装 issue；#181/#182 未落地前只运行“免费池内、超额暂停不收费”模式；本设计稿合入后 **#187 继续保持 open**。明确不在范围：长期运行的云端开发机、图形桌面和浏览器操作。
- **可选方案**：确认上述前置门禁 / 额外收紧前置条件。
- **本设计稿建议（仅供参考，不是决定）**：严格按四前置门禁执行，#187 保持 open 跟踪至实装完成。
- **不拍板时的默认状态**：保持 #187 open，不启动实装。

## 风险与未验证项清单

### 风险清单（写明风险、后果与已内置的规避）

- **平台成本倒挂**：免费池补贴 vs 平台侧 provisioned 内存磁盘 + egress + DO/Workers Logs/Observability + 验证器计算成本，若定价低估或等待审批时容器长挂，平台持续烧钱。规避：成本全项实测后再定价格与免费额度（所有数值 `待实测成本后由用户确定`）、默认超额 `pause_and_ask`、等待超过有界宽限窗口即 drain 后销毁（不靠 sleep、不长挂）。
- **MITM CA 与 rustls/webpki 客户端兼容性**：部分自带根证书的 Rust 客户端（如基于 `rustls` + `webpki-roots` 的 cargo/工具）可能不认 OS 库与环境变量里的 CF CA，导致白名单内包管理器 HTTPS 握手失败、环境自检失败无法跑任务。规避：启动出站自检 fail-closed（自检失败 0 计费销毁），L4 逐项实测 5 类客户端，不通的生态预设不开放或提供经审批的原生回退。
- **`worker 0.8.7` 源码删字段与 extern 绑定未编译确认**：`ContainerStartupOptions` `From` 删字段问题或 `js_sys`/`wasm_bindgen` 绑定签名写错会导致启动失败或拦截未生效。规避：绕开 `ContainerStartupOptions` 用 `Object` + `Reflect::set` 构造参数；所有 extern 集中在单个小模块并标“未编译确认”；spike 阶段第一步编译与真机验证，未验证通过不开关。
- **出站拦截 Handler 身份与 Host 头伪造**：容器内进程可控 `Host` 头、自报 `X-Run-Id`/`X-Account-Id` 头，若代理轻信会导致跨工单偷换身份或把注入 token 发往攻击域。规避：身份只取代理 loopback 绑定的 `props`（绑定 `run_id` 与固定 `binding_role`）；校验规范化 `url.hostname` 与 SNI/拦截 target 一致；代理主动构造目标 URL 而非转发客户端任意 URL；`redirect: "manual"` 不自动跟随跨域 30x。
- **白名单内站点被用来外泄已授权仓库代码的固有残余风险**：诚实写出——只要沙箱能读私有仓库源码，理论上就能向白名单内且允许写入的服务发送数据（例如把私有代码 `git commit` 或编码后 POST 到包源/白名单 API 的写接口），出站白名单与路径 ACL 只能缩小不能 100% 消除这一风险。规避：收紧白名单域名到最小必需集合、包源/CDN 域名只准 `GET`/`HEAD`、凭据注入域严格限定授权仓库的 `git-upload-pack` 只读路径、`git-receive-pack` 一律 403，并明确写明：云端执行只应在用户信任该仓库代码与任务（含不可信依赖脚本风险）的前提下使用；对保密要求高的仓库应留在本机受控执行（ADR-020 `:20`“需要保密的委托可留在受控设备本机”）。
- **`Desk` 12 active 上限与 4/64 审批上限对云长跑任务的约束**：`new_ticket` 在 active（含云端排队/运行/等审批）≥12 时报 `Error::Full`（`conversation.rs:420`）；`delivery.rs:65` 对单张工单 `self.approvals.len() >= 4 || self.answered.len() >= 64` 拒绝继续接收审批卡（`Error::Full`）。云任务若审批卡堆积触顶会丢后续审批事件。规避：预检检查 `Desk` active <12 并提示处理旧单（云端单不占本机名额但共享 `Desk` 12 active 计数，如实告知）；容器 agent 侧做审批合并/去重（同一工具同类请求合并或复用已批准 `ticket` 范围决策）；若仍触顶 4 个待审批卡，agent 暂停发新审批并停表转用户询问（`free_runtime_exhausted_paused` 同类暂停询问交互，文案标明审批队列已满），单帧 `Full` 错误只记 `cloud_run_events` 审计不拖垮整批事件。
- **回滚与孤儿容器风险**：回滚 Worker 代码不会销毁已在跑的 CF 容器，旧代码也不会为已持久化云单重新发 `out`，取消走旧 `send_job` 返回 `EXPIRED`，可能留下孤儿容器持续产生平台侧成本或挂着占位。规避：严格按 12.6 回滚 runbook 先排空销毁所有非终态 `cloud_runs` 并核对 `destroyed_at`/`destroy_evidence` 再切代码，或保留独立运维 reaper 定时清理超租约未心跳容器。

### 未验证项声明（逐条列出）

1. 本次纯文档任务没有编写或编译任何 Rust/WASM 代码，没有创建 `CloudRun` DO、容器镜像或出站代理，没有改动任何 `.rs`/`.ts`/`.py` 代码、`Cargo.toml`/`Cargo.lock` 或 `cloud/wrangler.toml`；
2. `worker 0.8.7` 中所有 `js_sys::Reflect`/`extern` 调用 `start`、`images`、`interceptOutbound*`、`monitor` 以及 `ctx.exports` 的 Rust 侧写法均**未编译确认**（仅依据本地 cargo registry 源码和 workerd `container.c++` 源码核对签名与行为）；
3. 方案编制阶段已在本机非编译仓库代码的方式验证的仅限于：Wrangler 4.176.0 `unstable_readConfig` 对容器/迁移配置组合的解析与 `migrations`/`exports` 互斥报错、`wrangler deploy --dry-run` 在 `dockerfile` 无 Docker daemon 时的报错与 `entry.js` 入口打包（esbuild 连同 `./build/index.js` 打包），以及纯 JS `wrangler dev --local` 下 `ctx.exports` 工厂传 `props` 到 `WorkerEntrypoint` handler 的行为（临时目录已清理）；本文作者未在本轮重跑这些本机实验；
4. Cloudflare 所有价格、配额、冷启动、计费粒度、R2 binding/代理字节是否免计 Containers egress、MITM CA 兼容性、非 80/443 端口与裸 IP 限制细节均未在真实 Cloudflare 账号实测（#455 尚无 Containers 实测数据）；所有 Kiana 免费时长和单价均为 `待实测成本后由用户确定`；CF 官方价格与配额数字是官方参考快照（2026-12-25/26 查阅）、非 Kiana 售价，默认配额可申请调高。

## 关联

- [ADR-020：一个账号的 Personal PM 与多台执行设备](ADR-020-ACCOUNT-PM.md)
- [本机派工的决定](ADR-019-DESK-DISPATCH.md)
- [长期决定](standing.md)
- [决策索引](README.md)
- [受管网络代理与企业代理](ADR-W09.md)、[云端 PM、多设备部署与 Mesh](ADR-W13.md)（这两个 ADR 是本机/既有设计思路参照，不代表 Cloudflare 容器侧已复用实现）
- [多设备运行路径](../17-account-pm.md)
- [账号管家用户操作](../user/account-pm.md)

关联 issue（纯文本列出）：#187（云端临时执行环境主 issue，本稿合入后仍保持 open）、#552（本设计稿任务）、#174（组织/空间/团队口径与计费原则）、#180（模型与云端计价）、#181（余额账本与预占结算）、#182（收款）、#277（按次搜索例外与 D06）、#185（云端主 PM 多步推理）、#455（真实账号链路验证）、#447（ADR 编号相关说明）、#189（防滥用方向）。