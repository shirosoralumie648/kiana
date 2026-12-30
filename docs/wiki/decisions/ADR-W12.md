# ADR-W12 四层记忆、代码引用核验与写入审批

> 当前模块归属。记忆、会话和客户端实现由 `kiana-memory`、`kiana-session` 和 `kiana-sdk` 承载。跨端 Mesh 线类型在 `kiana-protocol`。

## 状态

历史设计记录，当前实施范围与未交付目标见正文。对应 PRD §6.1、§6.4、§9.3、§12.2 `CTX-01` / `CJK-01` 和 §14.2。同步设备与云端的信任边界见 [ADR-W13](ADR-W13.md)，注入与审计契约见 [ADR-W03](ADR-W03.md)、[ADR-W14](ADR-W14.md)。原 Master PRD v2.2 对应章节，仅供历史追溯

## 背景与约束

`kiana-memory` 已有带修订的 Markdown 主题、可重建索引、基于 `git_head` 和文件 SHA-256 的召回校验，以及分域同步信封和冲突提案。会话接线在受信且持久保存的会话中默认开启本地记忆与召回（`autoExtract` 后台自动抽取仍默认关闭；临时会话、未受信项目、显式 `--no-memory`/`memory.enabled=false` 保持关闭）。`MemorySharingPolicy` 的共享许可独立且默认关闭。现有本地 `MemoryScope::{User, Project}` 是存储范围，`MemoryLayer` 是数据生命周期和同步边界，两者的迁移必须保留旧文件可读性。已实现 [`EnvCapabilityCard` 投影](../../../crates/kiana-memory/src/sync_layers/capability_card.rs)，只保留允许披露的字段，有效期为五分钟。跨设备投递仍按本 ADR 的目标阅读。已审核的项目测试检查候选批准后在条目正文记录规范化逻辑工作目录与验收时 `workspace revision`，供具体 Work 按当前验收条件匹配。记忆主题自上次核验满 28 天后退出活跃召回。缺少核验时间时从保存的计时起点算起，两者都缺失的旧条目按文件修改时间起算。`/dream` 重建索引时保留已过期的主题文件。细粒度引用索引和统一写入回执按下文的目标契约阅读。 [本地配置](../../../crates/kiana-memory/src/config.rs) · [会话接线](../../../crates/kiana-session/src/memory_wiring.rs) · [同步分层](../../../crates/kiana-memory/src/sync_layers.rs)

## 架构决策

| 分域 | 归属及有效边界 | 持久化与同步 |
| --- | --- | --- |
| `UserGlobal` | 经认证的 `user_id`，保存用户通用偏好 | 本地落盘，账号开启同步后在绑定设备间双向同步 |
| `ProjectShared` | `user_id` 与授权 `repo_fingerprint`，保存共享项目约定及代码事实 | 本地落盘，仅在允许该仓库的设备上同步，接收端重新核验引用 |
| `DeviceLocal` | `device_id`，保存工具链路径、CUDA、SSH 别名等本机观测 | 原件仅写本机，通过独立接口同步只读 `EnvCapabilityCard` |
| `EphemeralSession` | 临时会话实例及其 TTL，保存本轮有效的附加信息 | 仅存在 RAM，退出、关闭或到期即丢弃，所有磁盘、同步、导出和后台抽取路径拒绝该域 |

1. `repo_fingerprint` 采用带版本的规范化仓库身份，使用仓库根提交集合及规范化远端标识进行域分隔哈希。远端规范化去除用户认证、查询参数和本机路径。身份信息缺失、浅克隆根尚不完整或远端身份发生变化时先保留本地候选，待同一授权仓库重新绑定后方可同步。共享信封仅发送不透明的项目标识。入站和出站均校验账号、授权项目、域、条目修订、摘要及墓碑，重复送达幂等，分叉进入冲突预演。删除保留同域无正文墓碑，旧修订不得复活条目。
2. 能力卡单独建立版本化、短有效期的只读投影，白名单字段限于设备 ID、OS、GPU/Docker 能力和用户允许披露的仓库与分支显示名。服务端按设备认证、字段白名单、大小和时效验证。卡片没有目录授权、命令、内网地址、SSH 别名、原始设备记忆或凭据，派单仍由目标设备本地授权。
3. 每条代码事实必须有 `file_path`、`symbol` 或 `line_hash`，以及 `git_head`。索引键使用 `(repo_fingerprint, repo_relative_path)`，倒排值使用 `(entry_id, entry_revision, anchor_version, git_head, symbol?, line_hash?)`。引用以工作树作用域解析，拒绝越界、符号链接和不可信路径。召回候选先按预算排序，再按引用依赖对当前工作树做 JIT 核验。HEAD 不同触发受影响引用重验，内容未改的引用可在重新取证后保留，缺文件、定位不唯一、哈希不符或观测不可用的条目标记 `[STALE]` 并退出事实注入。具体 Work 的已审核测试检查还要求逻辑工作目录和验收时 `workspace revision` 严格匹配。只读核对结果可在本轮展示，刷新持久条目须走写入门禁。事实冲突优先级为当前直接指令、本机环境记忆、项目记忆、用户记忆。信任与权限始终先于该排序。
4. 自 `last_verified_at` 起满 28 天且未复验的条目离开活跃索引，进入同域、可恢复的归档。新条目在通过首次校验后起算，旧条目无验证时间时以导入时标记为待复验，并使用导入时间作为过渡期上界。浏览或编辑不能刷新验证时间。归档保存条目 ID、原修订、引用、时间和原因，复验恢复产生新修订。`MEMORY.md` 是最多 200 行或 25,000 字节的活跃索引，以近期复验和权重排序，明细按需读取 `topics/*.md`。`/dream` 在后台合并重复候选，遵从相同权限、冲突和提交规则。
5. 当前实施口径（#289）：可信且持久的工作区会话默认启用本地记忆、索引与召回，但后台自动抽取 `autoExtract` 仍默认关闭；用户明说「记住」时由宿主直接保存（未开记忆时先问一次是否打开，同意后持久开启并保存），模型主动写先经「记住 / 改一下再记 / 不记」确认；临时对话一律不保存；写入结果提供回执与 `/memory undo` 撤回。后续目标仍是在分域、脱敏、权限和引用门禁齐备后，评估 `Balanced` 预设的低风险后台抽取。当前实施口径（#362）：具体 Work 只注入与当前 `tests_passed:` 验收命令、规范化逻辑工作目录和验收时 `workspace revision` 匹配的已审核项目检查（按当前验收条件顺序去重、最多六条），无匹配或纯人工审阅不注入；PM Home 保留旧规则，旧格式正文对具体 Work 不注入。普通条目持久提交后发布包含分域、条目 ID 和修订的轻量写入回执，允许编辑、撤回或申请改存。提高共享范围和高敏感候选进入 `Pending`，待审候选独立限额并从召回、普通索引和同步过滤。通过时按候选内容摘要、基础修订、当前作用域和最新策略再次校验，在同一提交流程生成正式修订与回执。拒绝或到期时销毁候选正文，仅保留脱敏决策摘要。撤回生成同域删除修订，跨域改存须分别获得源与目标授权。Profile 的只读声明和全局停用优先于抽取与写入。

## 备选方案与权衡

| 方案 | 取舍 |
| --- | --- |
| 单一跨设备记忆库 | 合并简单，但相同路径在不同设备可能指向不同项目，还会暴露本机信息。采用四层分域和独立能力卡。 |
| 只在后台定时验证或每轮扫描全仓 | 前者会把刚失效的事实带进请求，后者影响每轮延迟。以引用倒排索引缩小范围，召回前核验被选候选。 |
| 每笔写入弹窗或全自动保存 | 前者打断常规操作，后者无法控制敏感数据传播。低风险写入用回执，高敏与跨域共享走待审流程。 |

## 代码落位与不变量

| 所有者 | 现有落位和实施责任 |
| --- | --- |
| `kiana-memory` | `entry::MemoryStateAnchors`、`MemoryEntry` 和 `recall::RecallSession` 已处理时间与文件锚点，`recall/anchors.rs::check_state_anchors` 以当前 HEAD 和文件 SHA-256 为基线。在此扩展版本化的引用定位与有界核验，召回缓存必须绑定仓库、工作树和条目修订。 [锚点类型](../../../crates/kiana-memory/src/entry/metadata.rs) · [核验](../../../crates/kiana-memory/src/recall/anchors.rs) |
| `kiana-memory` | `index::render_index`、`store::MemoryStore`、`service::MemoryService::{stage_replace,approve}` 是索引/写入基础，`sync_engine::PendingProposal`、`ProposalQueue` 是同步冲突处理基础。扩展现有写入口以记录归档和待审修订，抽取、手动编辑、同步均经同一存储写入边界。 [索引](../../../crates/kiana-memory/src/index.rs) · [服务](../../../crates/kiana-memory/src/service.rs) · [同步提案](../../../crates/kiana-memory/src/sync_engine/proposals.rs) |
| `kiana-session`、`kiana-sdk` 与历史云端接入 | `memory_wiring::MemoryWiringOptions`、`memory_admin` 接入本地启停、权限、召回、UI 和回执。`kiana-sdk::sync` 和 `kiana-memory::sync_layers` 有各自 DTO，按版本明确转换，特别覆盖大整数、域标签及墓碑，勿直接混用。形成此记录时，外部仓库 `kiana-cloud/worker/src/device_session_routes.ts` 中存在会话范围内的记忆路由；那里的状态不由本仓库 Wiki 保证。 [会话管理](../../../crates/kiana-session/src/memory_admin.rs) · [SDK 线契约](../../../crates/kiana-sdk/src/sync.rs) |

具体 Work 只复用与当前验收命令、逻辑工作目录和验收版本匹配的已审核项目检查，正文中的 `Work context:` 仅用于匹配，不构成新授权；PM Home 保留旧规则。召回结果以带来源的数据交给 `ContextCompiler` 请求层，已展示的记忆、待审正文和 `[STALE]` 观测都不得进入权威会话历史。即使设备已登录或账号启用同步，`DeviceLocal` 原件和 `EphemeralSession` 仍不可出站。

## 兼容性与回滚

双读旧 `MEMORY.md` 与 `topics/*.md`，通过现有索引重建能力补齐适用的元数据，未知归属留本机，缺引用的工程事实待核验。第一次迁移备份各域，按范围和修订核对后切换新 writer，保留空旧库与姓名/Slug 冲突样本。关闭共享或停用抽取时，仍可读本地条目和处理已记录墓碑。发现迁移错误时停新 writer，保存新版本及同步水位，恢复备份或按修订向前修复。兼容旧二进制以只读或独立数据目录运行，避免旧 writer 丢失域标签和墓碑。当前可用 `--no-memory` 关闭 CLI 会话中的记忆。进程级 `KIANA_DISABLE_MEMORY=1` 停用会话召回、记忆服务写入和自动抽取，并阻止记忆同步联网。用户仍可用 `kiana memory list` 和 `kiana memory show` 查看已有条目。 [CLI 解析](../../../crates/kiana-coding-agent/src/cli/args.rs) · [本地开关](../../../crates/kiana-memory/src/config.rs) · [同步开关](../../../crates/kiana-memory/src/sync_engine.rs)

## 可执行验证门禁

当前源码已有以下回归入口，覆盖锚点、旧格式、CJK、同步和本地存储。本切片以文档验收为准。

```bash
cargo test --locked -p kiana-memory --tests -- index_and_validation:: entry_v2:: recall_cjk:: sync_layers:: sync_engine::
cargo test --locked -p kiana-session --tests -- memory_compat:: memory_wiring_integration::
```

发布门禁 `CTX-01` / `CJK-01` 用两个拥有不同工作树的授权设备，在同一账号下运行真实会话并捕获 Provider 请求。有效记忆在单轮只出现一次，落盘时间线中为零次。改写引用、撤换引用路径、用测试时钟推进 28 天后，分别观察 `[STALE]`、拒绝注入和可恢复归档。将高敏候选置为 Pending，验证未审及旧基础修订的审批均不会改变索引。再检查合法审批只生成一个回执，撤回后旧修订不能复活。对 CLI/SDK 和云端接收接口分别断言设备原件和临时正文均为零条，能力卡只显示允许字段。以上属于实现阶段验收。
